//! The VO history: every VO that was with the user or passed through them, kept forever,
//! with only its status fields refreshed. Saved as JSON in %APPDATA%\VOControl.

use crate::vo::config::{history_path, write_atomic};
use crate::vo::sys;
use crate::vo::xlsx::Row;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// One line of the ISDP "Operation Log".
#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
#[serde(default)]
pub struct Op {
    pub at: i64,
    pub op: String,
    pub operator: String,
    pub result: String,
    pub comment: String,
}

/// A status change the robot saw between two checks.
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct Change {
    pub at: i64,
    pub status: String,
    pub level: String,
    pub handler: String,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct Vo {
    pub no: String,
    pub name: String,
    pub du_id: String,
    pub du_name: String,
    pub site_id: String,
    pub subcon: String,
    pub item_code: String,
    pub item: String,
    pub qty: String,
    pub unit: String,
    pub change_type: String,
    pub reason: String,
    pub description: String,
    pub submitted_by: String,
    /// Unix seconds, 0 when unknown.
    pub submitted_on: i64,
    pub status: String,
    pub level: String,
    pub role: String,
    pub handler: String,
    pub pr_no: String,
    pub po_no: String,
    /// In the user's Change Approval queue at the last check.
    pub with_me: bool,
    /// Was in the user's queue at some point.
    pub was_with_me: bool,
    pub first_seen: i64,
    /// Last time an export reported this VO.
    pub updated: i64,
    /// When the VO reached its current stage (0 when unknown).
    pub stage_since: i64,
    /// When it reached a final status (0 while open).
    pub done_at: i64,
    /// Operation log, oldest first.
    pub ops: Vec<Op>,
    pub changes: Vec<Change>,
    /// A "late" toast was already shown for the current stage.
    pub late_alerted: bool,
    /// The "total SLA passed" toast was already shown.
    pub total_alerted: bool,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Store {
    pub vos: BTreeMap<String, Vo>,
    /// Seconds the operation-log clock is ahead of UTC (the ISDP writes it in China time).
    pub op_offset: Option<i64>,
    pub last_check: i64,
    /// The full "passed through me" list was read once (all pages).
    pub backfilled: bool,
    /// The robot's own exports it could not delete from the ISDP list yet.
    pub stale_exports: Vec<String>,
    /// VOs the user removed from the control: the robot does not bring them back,
    /// unless one lands in the user's Change Approval queue again.
    pub excluded: BTreeSet<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    /// Change Approval: the user's queue.
    Approval,
    /// Change Query filtered by History Approvers = user.
    History,
    /// Change Query by VO number (tracked VOs).
    Query,
}

#[derive(Default, Debug)]
pub struct MergeOut {
    pub added: Vec<String>,
    /// VOs that just entered the user's queue.
    pub arrived: Vec<String>,
    pub changed: Vec<String>,
    pub seen: HashSet<String>,
    /// Rows left out: VOs that never involved the user, or that the user excluded.
    pub skipped: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SlaState {
    Ok,
    Near,
    Late,
    Done,
}

#[derive(Clone, Copy, Debug)]
pub struct Sla {
    pub elapsed: i64,
    pub limit: i64,
    pub frac: f32,
    pub state: SlaState,
}

/// The logged-in user, as the ISDP writes them ("Name 50055554").
#[derive(Clone, Default)]
pub struct Me {
    pub name: String,
}

impl Me {
    pub fn new(name: &str) -> Self {
        Self { name: name.trim().to_string() }
    }
    /// Employee number at the end of the name, e.g. "50055554".
    pub fn number(&self) -> &str {
        self.name.rsplit(' ').next().filter(|s| s.chars().any(|c| c.is_ascii_digit())).unwrap_or("")
    }
    pub fn is(&self, person: &str) -> bool {
        let p = person.trim();
        if self.name.is_empty() || p.is_empty() {
            return false;
        }
        let n = self.number();
        p.eq_ignore_ascii_case(&self.name) || (!n.is_empty() && p.ends_with(n))
    }
    pub fn in_list(&self, handlers: &str) -> bool {
        split_people(handlers).iter().any(|p| self.is(p))
    }
}

// ---------- parsing helpers ----------

/// "2026-12-10 18:10:34" or "2026-12-10" → wall-clock parts.
fn parse_naive(s: &str) -> Option<i64> {
    let s = s.trim();
    let (date, time) = s.split_once([' ', 'T']).unwrap_or((s, "00:00:00"));
    let mut d = date.split(['-', '/']);
    let (y, mo, da) = (d.next()?.parse().ok()?, d.next()?.parse().ok()?, d.next()?.parse().ok()?);
    let mut t = time.split(':');
    let h = t.next().and_then(|x| x.trim().parse().ok()).unwrap_or(0);
    let mi = t.next().and_then(|x| x.trim().parse().ok()).unwrap_or(0);
    let se = t.next().and_then(|x| x.trim().get(..2).unwrap_or(x).parse().ok()).unwrap_or(0);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&da) || y < 2000 {
        return None;
    }
    Some(sys::naive_unix(y, mo, da, h, mi, se))
}

const OP_KEYS: [&str; 6] = ["Operation:", "Operator:", "Operation Time:", "Operation Result:", "Approve Comment:", "Operation Detail:"];

/// Splits the ISDP "Operation Log" ("Operation:X,Operator:Y,Operation Time:Z,...;#Operation:...").
/// Comments may contain commas, so fields are cut at the next known key, not at commas.
/// Times are returned as wall-clock seconds (not yet converted to UTC).
pub fn parse_ops(log: &str) -> Vec<(i64, Op)> {
    let mut out = Vec::new();
    for chunk in log.split(";#") {
        let chunk = chunk.trim().trim_end_matches(';');
        if !chunk.contains("Operation:") {
            continue;
        }
        let mut pos: Vec<(usize, usize)> = Vec::new(); // (key index, start of key)
        let mut from = 0;
        for (k, key) in OP_KEYS.iter().enumerate() {
            let needle = if k == 0 { key.to_string() } else { format!(",{key}") };
            if let Some(i) = chunk[from..].find(&needle) {
                let at = from + i + if k == 0 { 0 } else { 1 };
                pos.push((k, at));
                from = at + key.len();
            }
        }
        let mut fields: [String; 6] = Default::default();
        for (n, &(k, at)) in pos.iter().enumerate() {
            let start = at + OP_KEYS[k].len();
            let end = pos.get(n + 1).map(|&(_, a)| a - 1).unwrap_or(chunk.len());
            if start <= end {
                fields[k] = chunk[start..end].trim().to_string();
            }
        }
        let Some(naive) = parse_naive(&fields[2]) else { continue };
        out.push((
            naive,
            Op {
                at: 0,
                op: fields[0].clone(),
                operator: fields[1].clone(),
                result: fields[3].clone(),
                comment: fields[4].clone(),
            },
        ));
    }
    out.sort_by_key(|(t, _)| *t);
    out
}

pub fn split_people(s: &str) -> Vec<String> {
    s.split([',', ';']).map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect()
}

/// "Gabriel Lima Leles 00892146" → "Gabriel Lima Leles".
pub fn person_name(p: &str) -> String {
    let p = p.trim();
    match p.rsplit_once(' ') {
        Some((name, id)) if id.chars().any(|c| c.is_ascii_digit()) => name.trim().to_string(),
        _ => p.to_string(),
    }
}

fn get<'a>(row: &'a Row, keys: &[&str]) -> &'a str {
    keys.iter().find_map(|k| row.get(*k).map(String::as_str).filter(|v| !v.is_empty())).unwrap_or("")
}

pub fn is_final_status(s: &str) -> bool {
    let s = s.to_ascii_uppercase();
    s.contains("COMPLETE") || s.contains("CANCEL") || s.contains("CLOSE")
}

impl Store {
    pub fn load() -> Self {
        Self::try_load().unwrap_or_default()
    }

    /// The history on disk, or None when it is missing or unreadable.
    pub fn try_load() -> Option<Self> {
        std::fs::read(history_path()).ok().and_then(|b| serde_json::from_slice(&b).ok())
    }

    pub fn save(&self) -> bool {
        let path = history_path();
        // Keep the previous version next to it, in case anything goes wrong.
        if path.exists() {
            let _ = std::fs::copy(&path, path.with_extension("bak.json"));
        }
        serde_json::to_vec(self).map(|j| write_atomic(&path, &j)).unwrap_or(false)
    }

    /// Learns how far the operation-log clock is from UTC by comparing each VO's
    /// "Submit" operation with its "VO Submitted On" (written in the user's time zone).
    fn learn_offset(&mut self, rows: &[Row]) {
        let local = sys::local_offset();
        let mut votes: HashMap<i64, usize> = HashMap::new();
        for r in rows {
            let Some(sub) = parse_naive(get(r, &["VO Submitted On"])) else { continue };
            let ops = parse_ops(get(r, &["Operation Log"]));
            let Some((t, _)) = ops.iter().find(|(_, o)| o.op.eq_ignore_ascii_case("Submit")) else { continue };
            let diff = t - sub;
            let hours = (diff as f64 / 3600.0).round() as i64;
            if (diff - hours * 3600).abs() <= 600 && hours.abs() <= 15 {
                *votes.entry(local + hours * 3600).or_default() += 1;
            }
        }
        if let Some((off, _)) = votes.into_iter().max_by_key(|(_, n)| *n) {
            self.op_offset = Some(off);
        }
    }

    fn op_offset(&self) -> i64 {
        self.op_offset.unwrap_or(8 * 3600) // ISDP logs in China time (UTC+8)
    }

    /// Folds one export into the history. Only status fields change on known VOs.
    pub fn merge(&mut self, rows: &[Row], src: Source, now: i64, me: &Me) -> MergeOut {
        self.learn_offset(rows);
        let op_off = self.op_offset();
        let local = sys::local_offset();
        let mut out = MergeOut::default();
        for r in rows {
            let no = get(r, &["VO Change No."]).trim().to_string();
            if no.is_empty() {
                continue;
            }
            let is_new = !self.vos.contains_key(&no);
            // Only VOs that involve the user enter the history. A lookup by number only
            // refreshes known VOs; "passed through me" must show the user in the log.
            if self.excluded.contains(&no) {
                if src == Source::Approval {
                    self.excluded.remove(&no);
                } else {
                    out.skipped += 1;
                    continue;
                }
            }
            if is_new {
                let involves_me = match src {
                    Source::Approval => true,
                    Source::History => {
                        me.in_list(get(r, &["Current Approval Handler"]))
                            || parse_ops(get(r, &["Operation Log"])).iter().any(|(_, o)| me.is(&o.operator))
                    }
                    Source::Query => false,
                };
                if !involves_me {
                    out.skipped += 1;
                    continue;
                }
            }
            out.seen.insert(no.clone());
            let v = self.vos.entry(no.clone()).or_insert_with(|| Vo { no: no.clone(), first_seen: now, ..Default::default() });
            if is_new {
                out.added.push(no.clone());
            }

            // Descriptive fields: keep what we have when this export lacks the column.
            let set = |slot: &mut String, val: &str| {
                if !val.trim().is_empty() {
                    *slot = val.trim().to_string();
                }
            };
            set(&mut v.name, get(r, &["VO Change Name"]));
            set(&mut v.du_id, get(r, &["DU ID"]));
            set(&mut v.du_name, get(r, &["DU Name"]));
            set(&mut v.site_id, get(r, &["Site ID"]));
            set(&mut v.subcon, get(r, &["Subcon Name"]));
            set(&mut v.item_code, get(r, &["Item Code"]));
            set(&mut v.item, get(r, &["Item Name"]));
            set(&mut v.qty, get(r, &["Qty (After Change)", "Quantity"]));
            set(&mut v.unit, get(r, &["Unit"]));
            set(&mut v.change_type, get(r, &["Change Type"]));
            set(&mut v.reason, get(r, &["Change Reason"]));
            set(&mut v.description, get(r, &["Change Description"]));
            set(&mut v.submitted_by, get(r, &["VO Submitted By"]));
            set(&mut v.pr_no, get(r, &["PR No.(New)", "PR No."]));
            set(&mut v.po_no, get(r, &["PO No.(New)", "PO No."]));
            if let Some(t) = parse_naive(get(r, &["VO Submitted On"])) {
                v.submitted_on = t - local;
            }

            let ops: Vec<Op> = parse_ops(get(r, &["Operation Log"]))
                .into_iter()
                .map(|(t, mut o)| {
                    o.at = t - op_off;
                    o
                })
                .collect();
            if !ops.is_empty() && ops.len() >= v.ops.len() {
                v.ops = ops;
            }

            let status = get(r, &["Current Status"]).trim().to_string();
            let level = get(r, &["Current Approval Level"]).trim().to_string();
            let role = get(r, &["Current Approval Role"]).trim().to_string();
            let handler = get(r, &["Current Approval Handler"]).trim().to_string();
            let moved = status != v.status || level != v.level || handler != v.handler;
            if moved && !status.is_empty() {
                if !is_new {
                    out.changed.push(no.clone());
                }
                v.changes.push(Change { at: now, status: status.clone(), level: level.clone(), handler: handler.clone() });
                if level != v.level {
                    v.late_alerted = false;
                }
                v.status = status;
                v.level = level;
                v.role = role;
                v.handler = handler;
            }
            v.updated = now;

            // When it reached the current stage: the latest operation, else when we saw it move.
            if let Some(last) = v.ops.last() {
                v.stage_since = last.at;
            } else if moved && !is_new {
                v.stage_since = now;
            } else if v.stage_since == 0 {
                v.stage_since = if v.submitted_on > 0 { v.submitted_on } else { now };
            }
            if is_final_status(&v.status) {
                if v.done_at == 0 {
                    v.done_at = v.ops.last().map(|o| o.at).filter(|t| *t > 0).unwrap_or(now);
                }
            } else {
                v.done_at = 0;
            }

            match src {
                Source::Approval => {
                    if !v.with_me {
                        out.arrived.push(no.clone());
                        v.late_alerted = false;
                    }
                    v.with_me = true;
                    v.was_with_me = true;
                }
                Source::History | Source::Query => {
                    // History Approvers lists the user by definition; a lookup by number
                    // shows it in the operation log.
                    if src == Source::History || v.ops.iter().any(|o| me.is(&o.operator)) {
                        v.was_with_me = true;
                    }
                    if !me.in_list(&v.handler) {
                        v.with_me = false;
                    }
                }
            }
        }
        out
    }

    /// Drops VOs that never were with the user (a query that came back unfiltered
    /// once brought the whole project). Returns how many went.
    pub fn prune_unrelated(&mut self) -> usize {
        let before = self.vos.len();
        self.vos.retain(|_, v| v.was_with_me || v.with_me);
        before - self.vos.len()
    }

    /// Removes VOs from the control and remembers them so checks do not bring them back.
    pub fn exclude(&mut self, nos: &[String]) -> usize {
        let mut n = 0;
        for no in nos {
            if self.vos.remove(no).is_some() {
                n += 1;
            }
            self.excluded.insert(no.clone());
        }
        n
    }

    /// After a successful Change Approval read: anything not in it has left the user's queue.
    pub fn close_queue(&mut self, in_queue: &HashSet<String>) {
        for v in self.vos.values_mut() {
            if v.with_me && !in_queue.contains(&v.no) {
                v.with_me = false;
            }
        }
    }

    /// Open VOs that no export refreshed in this check (they get looked up by number).
    pub fn stale_open(&self, refreshed: &HashSet<String>) -> Vec<String> {
        let mut v: Vec<&Vo> = self.vos.values().filter(|v| !v.is_final() && !refreshed.contains(&v.no)).collect();
        v.sort_by_key(|v| std::cmp::Reverse(v.updated));
        v.into_iter().map(|v| v.no.clone()).collect()
    }
}

impl Vo {
    pub fn is_final(&self) -> bool {
        is_final_status(&self.status)
    }

    /// Open but back with the subcontractor (draft, sent back, not submitted yet):
    /// not counted in the flow, the SLAs or the alerts.
    pub fn in_submission(&self) -> bool {
        if self.is_final() {
            return false;
        }
        let level = self.level.trim();
        let status = self.status.trim().to_ascii_uppercase();
        !(level.starts_with("Change Request Approval") || level == "PR Issue" || level == "PO Generation" || status.starts_with("PR_"))
    }

    /// Open and past the subcontractor: what the SLAs follow.
    pub fn counts(&self) -> bool {
        !self.is_final() && !self.in_submission()
    }

    /// First submission: the earliest "Submit" in the log, else "VO Submitted On"
    /// (the ISDP moves that one forward when the VO is sent again).
    pub fn started(&self) -> i64 {
        let first_submit = self.ops.iter().filter(|o| o.op.eq_ignore_ascii_case("Submit") && o.at > 0).map(|o| o.at).min();
        [first_submit.unwrap_or(0), self.submitted_on]
            .into_iter()
            .filter(|t| *t > 0)
            .min()
            .unwrap_or(self.first_seen)
    }

    /// Total time from the first submission to the end (or to now while open), against `days`.
    /// Finished VOs keep their fraction, so "finished within the SLA" can be read too.
    pub fn total(&self, now: i64, days: u32) -> Sla {
        let limit = days.max(1) as i64 * 86_400;
        let end = if self.is_final() && self.done_at > 0 { self.done_at } else { now };
        let elapsed = (end - self.started()).max(0);
        let frac = elapsed as f32 / limit as f32;
        let state = if self.is_final() {
            SlaState::Done
        } else if frac >= 1.0 {
            SlaState::Late
        } else if frac >= 0.75 {
            SlaState::Near
        } else {
            SlaState::Ok
        };
        Sla { elapsed, limit, frac, state }
    }

    pub fn stage_start(&self) -> i64 {
        [self.stage_since, self.submitted_on, self.first_seen].into_iter().find(|t| *t > 0).unwrap_or(0)
    }

    pub fn sla(&self, now: i64, sla_me_h: u32, sla_stage_h: u32) -> Sla {
        if self.is_final() {
            let start = if self.submitted_on > 0 { self.submitted_on } else { self.first_seen };
            let end = if self.done_at > 0 { self.done_at } else { now };
            return Sla { elapsed: (end - start).max(0), limit: 0, frac: 1.0, state: SlaState::Done };
        }
        let limit = (if self.with_me { sla_me_h } else { sla_stage_h }).max(1) as i64 * 3600;
        let elapsed = (now - self.stage_start()).max(0);
        let frac = elapsed as f32 / limit as f32;
        let state = if frac >= 1.0 {
            SlaState::Late
        } else if frac >= 0.75 {
            SlaState::Near
        } else {
            SlaState::Ok
        };
        Sla { elapsed, limit, frac, state }
    }

    /// How long the user took on their last action (from the operation before it).
    pub fn my_response(&self, me: &Me) -> Option<(Op, i64)> {
        let i = self.ops.iter().rposition(|o| me.is(&o.operator))?;
        let mine = self.ops[i].clone();
        let before = if i > 0 { self.ops[i - 1].at } else { self.submitted_on };
        Some((mine.clone(), if before > 0 { mine.at - before } else { -1 }))
    }

    pub fn status_label(&self) -> String {
        status_label(&self.status)
    }

    pub fn level_label(&self) -> String {
        level_label(&self.level)
    }

    /// "PCM · Gabriel Lima Leles, Danilo Lima Celezinski +4"
    pub fn handler_short(&self, me: &Me) -> String {
        let people = split_people(&self.handler);
        if people.is_empty() {
            return String::new();
        }
        let mine = people.iter().any(|p| me.is(p));
        let others: Vec<String> = people.iter().filter(|p| !me.is(p)).map(|p| person_name(p)).collect();
        let mut s = String::new();
        if mine {
            s.push_str("Você");
            if !others.is_empty() {
                s.push_str(&format!(" e mais {}", others.len()));
            }
        } else {
            s.push_str(&others.iter().take(2).cloned().collect::<Vec<_>>().join(", "));
            if others.len() > 2 {
                s.push_str(&format!(" +{}", others.len() - 2));
            }
        }
        if self.role.is_empty() {
            s
        } else {
            format!("{} · {s}", self.role)
        }
    }

    pub fn matches(&self, q: &str) -> bool {
        if q.is_empty() {
            return true;
        }
        let q = q.to_lowercase();
        [&self.no, &self.name, &self.site_id, &self.du_name, &self.du_id, &self.subcon, &self.item, &self.reason, &self.handler, &self.pr_no, &self.po_no]
            .iter()
            .any(|f| f.to_lowercase().contains(&q))
    }
}

pub fn status_label(s: &str) -> String {
    match s.trim().to_ascii_uppercase().as_str() {
        "" => "Sem status".into(),
        "WAITING_VO_APPROVE" => "Em aprovação".into(),
        "COMPLETED" => "Concluída".into(),
        "CANCELLED" | "CANCELED" => "Cancelada".into(),
        "PR_AUTO_ISSUE_FAILED" => "Falha ao emitir PR".into(),
        other => {
            let words: Vec<String> = other
                .split('_')
                .filter(|w| !w.is_empty())
                .map(|w| {
                    let w = w.to_lowercase();
                    let mut c = w.chars();
                    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
                })
                .collect();
            words.join(" ")
        }
    }
}

pub fn level_label(l: &str) -> String {
    let t = l.trim();
    if let Some(n) = t.strip_prefix("Change Request Approval") {
        return format!("Aprovação nível {}", n.trim());
    }
    match t {
        "Change Request Submission" => "Submissão".into(),
        "PO Generation" => "Geração de PO".into(),
        "PR Issue" => "Emissão de PR".into(),
        _ => t.to_string(),
    }
}

// ---------- CSV ----------

fn csv_cell(s: &str) -> String {
    let s = s.replace(['\r', '\n'], " ");
    if s.contains([';', '"']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    }
}

/// Excel-friendly CSV (UTF-8 BOM, ';' separator) of the whole history.
pub fn to_csv(vos: &[Vo], now: i64, sla_me_h: u32, sla_stage_h: u32, sla_total_d: u32, me: &Me) -> String {
    let mut out = String::from("\u{feff}");
    let head = [
        "VO Change No.", "VO Change Name", "Site ID", "DU ID", "Subcontratada", "Item", "Qtd", "Status", "Etapa", "Papel",
        "Com quem está", "Com você", "Submetida por", "Submetida em", "Na etapa desde", "Horas na etapa", "SLA (h)",
        "Situação do SLA", "1ª submissão", "Dias desde a 1ª submissão", "SLA total (dias)", "Situação do SLA total", "Sua última ação", "Sua ação em", "Seu tempo de resposta (h)", "Finalizada em", "PR novo", "PO novo",
        "Visto pela 1ª vez", "Atualizado em",
    ];
    out.push_str(&head.join(";"));
    out.push_str("\r\n");
    let d = |t: i64| if t > 0 { sys::full_date(t) } else { String::new() };
    let h = |s: i64| format!("{:.1}", s as f64 / 3600.0).replace('.', ",");
    for v in vos {
        let sla = v.sla(now, sla_me_h, sla_stage_h);
        let state = match sla.state {
            SlaState::Ok => "No prazo",
            SlaState::Near => "Perto do limite",
            SlaState::Late => "Fora do SLA",
            SlaState::Done => "Finalizada",
        };
        let total = v.total(now, sla_total_d);
        let total_state = match total.state {
            SlaState::Ok => "No prazo",
            SlaState::Near => "Perto do limite",
            SlaState::Late => "Passou do SLA total",
            SlaState::Done if total.frac > 1.0 => "Finalizada após o SLA total",
            SlaState::Done => "Finalizada no SLA total",
        };
        let mine = v.my_response(me);
        let cells = [
            v.no.clone(),
            v.name.clone(),
            v.site_id.clone(),
            v.du_id.clone(),
            v.subcon.clone(),
            v.item.clone(),
            v.qty.clone(),
            v.status_label(),
            v.level_label(),
            v.role.clone(),
            split_people(&v.handler).iter().map(|p| person_name(p)).collect::<Vec<_>>().join(", "),
            if v.with_me { "Sim".into() } else { "Não".into() },
            v.submitted_by.clone(),
            d(v.submitted_on),
            if v.is_final() { String::new() } else { d(v.stage_start()) },
            if v.is_final() { String::new() } else { h(sla.elapsed) },
            if v.is_final() { String::new() } else { (sla.limit / 3600).to_string() },
            state.into(),
            d(v.started()),
            format!("{:.1}", total.elapsed as f64 / 86_400.0).replace('.', ","),
            sla_total_d.to_string(),
            total_state.into(),
            mine.as_ref().map(|(o, _)| format!("{} ({})", o.op, o.result)).unwrap_or_default(),
            mine.as_ref().map(|(o, _)| d(o.at)).unwrap_or_default(),
            mine.as_ref().filter(|(_, s)| *s >= 0).map(|(_, s)| h(*s)).unwrap_or_default(),
            d(v.done_at),
            v.pr_no.clone(),
            v.po_no.clone(),
            d(v.first_seen),
            d(v.updated),
        ];
        out.push_str(&cells.iter().map(|c| csv_cell(c)).collect::<Vec<_>>().join(";"));
        out.push_str("\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn op_log_with_commas_in_comment() {
        let log = "Operation:Level-2Approval,Operator:Andre Luis Simioni 00819335,Operation Time:2026-12-11 04:02:32,Operation Result:agree,Approve Comment:ok,Operation Detail:;#Operation:Level-1Approval,Operator:Gabriel Vicente Bonatto 50055554,Operation Time:2026-12-11 00:54:08,Operation Result:Agreed,Approve Comment:Cables were short, so a revisit, was needed.,Operation Detail:;#Operation:Submit,Operator:CarlosEduardo,Operation Time:2026-12-10 21:10:39,Operation Result:submit,Approve Comment:ok,Operation Detail:;";
        let ops = parse_ops(log);
        assert_eq!(ops.len(), 3);
        assert_eq!(ops[0].1.op, "Submit");
        assert_eq!(ops[1].1.operator, "Gabriel Vicente Bonatto 50055554");
        assert_eq!(ops[1].1.comment, "Cables were short, so a revisit, was needed.");
        assert_eq!(ops[2].1.result, "agree");
        assert!(ops[0].0 < ops[1].0 && ops[1].0 < ops[2].0);
    }

    #[test]
    fn me_matching() {
        let me = Me::new("Gabriel Vicente Bonatto 50055554");
        assert!(me.in_list("Gabriel Lima Leles 00892146,Gabriel Vicente Bonatto 50055554"));
        assert!(!me.in_list("Gabriel Lima Leles 00892146"));
        assert_eq!(me.number(), "50055554");
    }

    #[test]
    fn labels() {
        assert_eq!(level_label("Change Request Approval3"), "Aprovação nível 3");
        assert_eq!(status_label("WAITING_PR_APPROVE"), "Waiting Pr Approve");
        assert_eq!(person_name("Marcos Paulo da Silva 00746974"), "Marcos Paulo da Silva");
    }
}
