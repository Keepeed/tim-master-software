//! Outlook via COM (IDispatch late-bound) — porte de `_open_outlook` do tms_tool_gui.py.
//!
//! Estratégia "tudo ou nada", como no Python: tenta exibir todos os emails; se
//! algum falhar, fecha os já abertos sem salvar e grava todos como .msg em
//! Emails/AAAA/MM/DD.N.

use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, CLSIDFromProgID, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize, DISPATCH_FLAGS, DISPATCH_METHOD, DISPATCH_PROPERTYGET, DISPATCH_PROPERTYPUT, DISPPARAMS,
    EXCEPINFO, IDispatch,
};
use windows::Win32::System::Ole::DISPID_PROPERTYPUT;
use windows::Win32::System::Variant::VARIANT;
use windows::core::{GUID, HSTRING, PCWSTR, w};

use crate::config::dated_folder;
use crate::email::{Email, safe_filename, with_inline_image};
use crate::log::Logger;

const LOCALE_USER_DEFAULT: u32 = 0x0400;
const OL_MAIL_ITEM: i32 = 0;
const OL_DISCARD: i32 = 1;

/// Inicializa COM (STA) na thread atual enquanto existir.
pub struct ComApartment {
    owned: bool,
}

impl ComApartment {
    pub fn init_sta() -> Result<Self> {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr == RPC_E_CHANGED_MODE {
            // Thread já está em outro modo COM; segue sem desinicializar.
            return Ok(Self { owned: false });
        }
        hr.ok().context("CoInitializeEx falhou")?;
        Ok(Self { owned: true })
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.owned {
            unsafe { CoUninitialize() };
        }
    }
}

/// Objeto COM acessado por nome (como o `win32com.client.Dispatch` do Python).
struct Disp(IDispatch);

impl Disp {
    fn dispid(&self, name: &str) -> Result<i32> {
        let wide = HSTRING::from(name);
        let names = [PCWSTR(wide.as_ptr())];
        let mut id = 0i32;
        unsafe { self.0.GetIDsOfNames(&GUID::zeroed(), names.as_ptr(), 1, LOCALE_USER_DEFAULT, &mut id) }
            .with_context(|| format!("Outlook não reconhece '{name}'"))?;
        Ok(id)
    }

    fn invoke(&self, name: &str, flags: DISPATCH_FLAGS, mut args: Vec<VARIANT>) -> Result<VARIANT> {
        let id = self.dispid(name)?;
        args.reverse(); // IDispatch recebe os argumentos em ordem inversa
        let mut named = DISPID_PROPERTYPUT;
        let is_put = flags == DISPATCH_PROPERTYPUT;
        let params = DISPPARAMS {
            rgvarg: if args.is_empty() { std::ptr::null_mut() } else { args.as_mut_ptr() },
            rgdispidNamedArgs: if is_put { &mut named } else { std::ptr::null_mut() },
            cArgs: args.len() as u32,
            cNamedArgs: if is_put { 1 } else { 0 },
        };
        let mut result = VARIANT::default();
        let mut excep: EXCEPINFO = unsafe { std::mem::zeroed() };
        let r = unsafe {
            self.0.Invoke(id, &GUID::zeroed(), LOCALE_USER_DEFAULT, flags, &params, Some(&mut result), Some(&mut excep), None)
        };
        let desc = unsafe {
            let d = ManuallyDrop::take(&mut excep.bstrDescription);
            drop(ManuallyDrop::take(&mut excep.bstrSource));
            drop(ManuallyDrop::take(&mut excep.bstrHelpFile));
            String::from_utf16_lossy(&d)
        };
        r.map_err(|e| {
            if desc.is_empty() { anyhow!("Outlook.{name}: {e}") } else { anyhow!("Outlook.{name}: {desc}") }
        })?;
        Ok(result)
    }

    fn call(&self, name: &str, args: Vec<VARIANT>) -> Result<VARIANT> {
        self.invoke(name, DISPATCH_FLAGS(DISPATCH_METHOD.0 | DISPATCH_PROPERTYGET.0), args)
    }

    fn get(&self, name: &str) -> Result<VARIANT> {
        self.call(name, vec![])
    }

    fn put(&self, name: &str, value: VARIANT) -> Result<()> {
        self.invoke(name, DISPATCH_PROPERTYPUT, vec![value]).map(|_| ())
    }
}

fn as_disp(v: &VARIANT, what: &str) -> Result<Disp> {
    IDispatch::try_from(v).map(Disp).with_context(|| format!("Outlook: '{what}' não é um objeto"))
}

pub struct Outlook {
    app: Disp,
}

#[derive(Debug)]
pub enum OutlookResult {
    Displayed(usize),
    SavedMsg { folder: PathBuf, files: Vec<PathBuf> },
}

impl Outlook {
    /// Requer COM inicializado na thread (ver `ComApartment`).
    pub fn connect() -> Result<Self> {
        let clsid = unsafe { CLSIDFromProgID(w!("Outlook.Application")) }
            .context("Outlook não encontrado nesta máquina")?;
        let app: IDispatch = unsafe { CoCreateInstance(&clsid, None, CLSCTX_LOCAL_SERVER) }
            .context("Não foi possível abrir o Outlook")?;
        Ok(Self { app: Disp(app) })
    }

    /// Cria o email. Com `print`, a imagem vai anexada como imagem do corpo
    /// (Content-ID, anexo oculto) no lugar do lembrete "[ADICIONAR PRINT...]".
    fn new_mail(&self, email: &Email, print: Option<&Path>, log: &Logger) -> Result<Disp> {
        let item = as_disp(&self.app.call("CreateItem", vec![OL_MAIL_ITEM.into()])?, "CreateItem")?;
        item.put("To", email.to.as_str().into())?;
        if !email.cc.is_empty() {
            item.put("CC", email.cc.as_str().into())?;
        }
        item.put("Subject", email.subject.as_str().into())?;
        let mut body = email.body.clone();
        if let Some(p) = print {
            let cid = p.file_name().map(|n| n.to_string_lossy().replace(' ', "_")).unwrap_or_else(|| "isdp.png".into());
            match Self::attach_inline(&item, p, &cid) {
                Ok(()) => body = with_inline_image(&body, &cid),
                Err(e) => log.log(format!("  ⚠️ Print do ISDP não anexado ({}): {e:#}", p.display())),
            }
        }
        item.put("HTMLBody", body.as_str().into())?;
        Ok(item)
    }

    fn attach_inline(item: &Disp, path: &Path, cid: &str) -> Result<()> {
        const PR_ATTACH_CONTENT_ID: &str = "http://schemas.microsoft.com/mapi/proptag/0x3712001F";
        const PR_ATTACHMENT_HIDDEN: &str = "http://schemas.microsoft.com/mapi/proptag/0x7FFE000B";
        let atts = as_disp(&item.get("Attachments")?, "Attachments")?;
        let att = as_disp(&atts.call("Add", vec![path.to_string_lossy().as_ref().into()])?, "Attachment")?;
        let pa = as_disp(&att.get("PropertyAccessor")?, "PropertyAccessor")?;
        pa.call("SetProperty", vec![PR_ATTACH_CONTENT_ID.into(), cid.into()])?;
        let _ = pa.call("SetProperty", vec![PR_ATTACHMENT_HIDDEN.into(), true.into()]);
        Ok(())
    }

    /// Resolve os destinatários contra o catálogo de endereços e registra no log.
    /// (O Python chamava `MailItem.CheckNames()`, que não existe no modelo de
    /// objetos do Outlook e sempre falhava; o equivalente é `Recipients.ResolveAll()`.)
    fn check_names(item: &Disp, log: &Logger) -> Result<()> {
        let recipients = as_disp(&item.get("Recipients")?, "Recipients")?;
        recipients.call("ResolveAll", vec![])?;
        let total = i32::try_from(&recipients.get("Count")?).unwrap_or(0);
        let mut unresolved = Vec::new();
        for i in 1..=total {
            let r = as_disp(&recipients.call("Item", vec![i.into()])?, "Recipient")?;
            if !bool::try_from(&r.get("Resolved")?).unwrap_or(false) {
                let name = r.get("Name").ok().map(|v| v.to_string()).unwrap_or_default();
                unresolved.push(name);
            }
        }
        if unresolved.is_empty() {
            log.log(format!("  ✅ Check Names: todos os {total} destinatário(s) resolvido(s)"));
        } else {
            log.log(format!(
                "  ⚠️ Check Names: {}/{total} não resolvido(s): {}",
                unresolved.len(),
                unresolved.join("; ")
            ));
        }
        Ok(())
    }

    /// `prints[i]` = print do ISDP do email `i` (pode faltar).
    pub fn open_emails(
        &self,
        emails: &[Email],
        prints: &[Option<PathBuf>],
        emails_dir: &Path,
        force_msg: bool,
        log: &Logger,
    ) -> Result<OutlookResult> {
        let print_of = |i: usize| prints.get(i).and_then(|p| p.as_deref());
        let mut displayed: Vec<Disp> = Vec::new();
        let mut failed = force_msg;

        if !force_msg {
            for (i, email) in emails.iter().enumerate() {
                let item = self.new_mail(email, print_of(i), log)?;
                if let Err(e) = item.call("Display", vec![false.into()]) {
                    log.log(format!("  ⚠️ Display falhou para '{}': {e:#}", email.subject));
                    failed = true;
                    break;
                }
                if let Err(e) = Self::check_names(&item, log) {
                    log.log(format!("  ⚠️ Check Names falhou: {e:#}"));
                }
                displayed.push(item);
            }
            if !failed {
                log.log(format!("  ✅ {} email(s) aberto(s) no Outlook", displayed.len()));
                return Ok(OutlookResult::Displayed(displayed.len()));
            }
            log.log(format!("  ⚠️ Fechando {} email(s) já aberto(s) e salvando todos como .msg...", displayed.len()));
            for item in &displayed {
                let _ = item.call("Close", vec![OL_DISCARD.into()]);
            }
        }

        let folder = dated_folder(emails_dir)?;
        let mut files = Vec::new();
        for (i, email) in emails.iter().enumerate() {
            let item = self.new_mail(email, print_of(i), log)?;
            let path = folder.join(format!("{}.msg", safe_filename(&email.subject)));
            item.call("SaveAs", vec![path.to_string_lossy().as_ref().into()])?;
            log.log(format!("  ✅ Email salvo: {}", path.display()));
            files.push(path);
        }
        log.log(format!("  📧 {} email(s) salvo(s) em: {} — abra os arquivos .msg para visualizar.", files.len(), folder.display()));
        Ok(OutlookResult::SavedMsg { folder, files })
    }
}
