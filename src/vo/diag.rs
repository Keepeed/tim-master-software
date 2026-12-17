//! Diagnostics of the Controle de VOs and the backup (the old `VOControl.exe --parse`,
//! `--check-test`, ...), now `tms_tool vo <subcomando>`. They print to the console.
//!
//! Only `parse` and `snapshot-test` stay on this computer; the others open the robot's
//! browser against the real ISDP/OneBox, exactly like the old flags did.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::vo::{backup, browser, config, engine, isdp, store, sys, xlsx};

/// Reads exports into a throw-away history and prints what the app would show.
pub fn parse(files: &[PathBuf], me: Option<String>) {
    let me = store::Me::new(&me.unwrap_or_else(|| config::Config::load().me_name));
    let mut st = store::Store::default();
    let now = sys::unix_now();
    for f in files {
        let name = f.display();
        let src = if f.to_string_lossy().contains("Approved") { store::Source::Approval } else { store::Source::History };
        match xlsx::read(f) {
            Ok(rows) => {
                let m = st.merge(&rows, src, now, &me);
                println!("{name}: {} linhas, {} novas, fonte {src:?}", rows.len(), m.added.len());
            }
            Err(e) => println!("{name}: ERRO {e}"),
        }
    }
    println!("offset do log: {:?} h | offset local: {} h", st.op_offset.map(|o| o / 3600), sys::local_offset() / 3600);
    for v in st.vos.values().rev().take(12) {
        let sla = v.sla(now, 24, 48);
        println!(
            "{} | {} | {} | {} | com você={} | etapa desde {} | {:?} {:.0}% | quem: {} | sua resposta: {:?}",
            v.no,
            v.site_id,
            v.status_label(),
            v.level_label(),
            v.with_me,
            sys::full_date(v.stage_start()),
            sla.state,
            sla.frac * 100.0,
            v.handler_short(&me),
            v.my_response(&me).map(|(o, s)| format!("{} {} ({})", o.op, o.result, sys::span(s)))
        );
    }
}

/// One full check against the ISDP with a step trace on stderr. Updates the real history.
pub fn check_test(visible: bool) {
    browser::set_trace(true);
    let mut cfg = config::Config::load();
    if visible {
        cfg.visible_browser = true;
    }
    let shared = Arc::new(Mutex::new(engine::Shared::new(false)));
    let mut e = engine::Engine::new(cfg, shared.clone());
    let r = e.check(true);
    for l in shared.lock().unwrap().log.iter().rev() {
        eprintln!("log: {}", l.text);
    }
    match r {
        Ok(s) => println!("OK: {s}"),
        Err(e) => println!("ERRO: {e}"),
    }
    sys::kill_browser();
}

/// Deletes from the ISDP export list the robot's exports a check could not delete. Creates none.
pub fn cleanup_exports() {
    browser::set_trace(true);
    let cfg = config::Config::load();
    let mut st = store::Store::load();
    let ids = st.stale_exports.clone();
    println!("pendentes: {ids:?}");
    if !ids.is_empty() {
        match isdp::Isdp::start(cfg.browser, true, &cfg.portal()) {
            Ok(mut s) => {
                let left = s.delete_leftovers(&ids);
                s.finish();
                if let Some(mut fresh) = store::Store::try_load() {
                    fresh.stale_exports = left.clone();
                    st = fresh;
                } else {
                    st.stale_exports = left.clone();
                }
                st.save();
                println!("OK: restam {left:?}");
            }
            Err(e) => println!("ERRO: {e}"),
        }
    }
    sys::kill_browser();
}

/// Change Query by VO number only: exports, downloads, prints what came, deletes the export.
/// Does not touch the history.
pub fn numbers_test(nos: &[String]) {
    browser::set_trace(true);
    let cfg = config::Config::load();
    let dir = config::downloads_dir();
    match isdp::Isdp::start(cfg.browser, true, &cfg.portal()) {
        Ok(mut s) => {
            match s.export_numbers(nos) {
                Ok(Some(e)) => match s.collect(&[e], &dir, true) {
                    Ok(c) => {
                        for (_, path) in c.files {
                            match xlsx::read(&path) {
                                Ok(rows) => {
                                    let got: Vec<&str> = rows.iter().filter_map(|r| r.get("VO Change No.").map(String::as_str)).collect();
                                    println!("OK: {} linhas: {:?}", rows.len(), got);
                                }
                                Err(e) => println!("ERRO lendo: {e}"),
                            }
                            let _ = std::fs::remove_file(path);
                        }
                        if let Some(w) = c.warning {
                            println!("AVISO: {w}");
                        }
                    }
                    Err(e) => println!("ERRO baixando: {e}"),
                },
                Ok(None) => println!("OK: nenhuma VO encontrada"),
                Err(e) => println!("ERRO: {e}{}", s.b.capture_debug("numbers_test")),
            }
            s.finish();
        }
        Err(e) => println!("ERRO: {e}"),
    }
    sys::kill_browser();
}

/// Copies an Excel workbook the way the backup does (unsaved edits included).
pub fn snapshot_test(src: &Path, dest: &Path) {
    backup::snapshot::com_init();
    let probe = backup::snapshot::probe(src);
    let r = backup::snapshot::take(&probe, src, dest);
    println!("open={} dirty={} result={:?}", probe.open, probe.dirty, r);
}

/// Uploads one file to a OneBox folder with the backup's browser session.
pub fn upload_test(url: &str, file: &Path, visible: bool) {
    backup::uploader::set_trace(true);
    let cfg = backup::config::Config::load();
    let files = vec![file.to_path_buf()];
    let r = backup::uploader::upload_batch(
        cfg.browser,
        visible,
        url,
        &cfg.upload_candidates(),
        &files,
        std::time::Duration::from_secs(60),
        |p, r| println!("arquivo {}: {:?}", p.display(), r),
    );
    println!("sessao: {r:?}");
    backup::kill_browser();
}
