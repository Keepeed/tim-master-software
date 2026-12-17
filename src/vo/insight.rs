//! What the history says: the stages of the flow, who works at each approval level,
//! and the numbers behind the Análises tab. Pure computation (no UI), so it is testable.

use crate::vo::store::{self, Me, SlaState, Vo};
use std::collections::HashMap;

pub const DAY: i64 = 86_400;
pub const LEVELS: usize = 6;

/// Where a VO is in the ISDP flow.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Stage {
    /// With the subcontractor (draft, sent back): not counted.
    Submission,
    /// Approval level 1 to 6.
    Level(u8),
    Pr,
    Po,
    Done,
    Closed,
}

/// The flow the board follows, step by step.
pub const FLOW: [Stage; 9] = [
    Stage::Level(1),
    Stage::Level(2),
    Stage::Level(3),
    Stage::Level(4),
    Stage::Level(5),
    Stage::Level(6),
    Stage::Pr,
    Stage::Po,
    Stage::Done,
];

/// The open steps (everything in FLOW but Done).
pub const OPEN_STEPS: usize = 8;

const LEVEL_NAMES: [&str; LEVELS] = ["Nível 1", "Nível 2", "Nível 3", "Nível 4", "Nível 5", "Nível 6"];
const LEVEL_SHORT: [&str; LEVELS] = ["N1", "N2", "N3", "N4", "N5", "N6"];
/// Roles seen in this project's ISDP, used until the history shows a VO at the level.
const KNOWN_ROLES: [&str; LEVELS] = ["PCM", "PM", "TD", "", "", ""];

impl Stage {
    pub fn of(vo: &Vo) -> Stage {
        let status = vo.status.trim().to_ascii_uppercase();
        if status == "COMPLETED" {
            return Stage::Done;
        }
        if vo.is_final() {
            return Stage::Closed;
        }
        if vo.in_submission() {
            return Stage::Submission;
        }
        let level = vo.level.trim();
        if let Some(n) = level.strip_prefix("Change Request Approval") {
            return Stage::Level(n.trim().parse::<u8>().unwrap_or(1).clamp(1, LEVELS as u8));
        }
        if level == "PO Generation" {
            return Stage::Po;
        }
        Stage::Pr
    }

    /// Position in FLOW (None for Submission and Closed).
    pub fn pos(self) -> Option<usize> {
        FLOW.iter().position(|&s| s == self)
    }

    pub fn name(self) -> &'static str {
        match self {
            Stage::Submission => "Submissão",
            Stage::Level(n) => LEVEL_NAMES[lvl(n)],
            Stage::Pr => "Emissão de PR",
            Stage::Po => "Geração de PO",
            Stage::Done => "Concluídas",
            Stage::Closed => "Canceladas",
        }
    }

    /// "N3", "PR", "PO": steps and tags.
    pub fn short(self) -> &'static str {
        match self {
            Stage::Submission => "Submissão",
            Stage::Level(n) => LEVEL_SHORT[lvl(n)],
            Stage::Pr => "PR",
            Stage::Po => "PO",
            Stage::Done => "Concluída",
            Stage::Closed => "Cancelada",
        }
    }
}

fn lvl(n: u8) -> usize {
    (n.clamp(1, LEVELS as u8) - 1) as usize
}

/// "Level-3Approval" → 3.
pub fn level_of_op(op: &str) -> Option<usize> {
    let n = op.trim().strip_prefix("Level-")?.strip_suffix("Approval")?.trim().parse::<usize>().ok()?;
    (1..=LEVELS).contains(&n).then_some(n)
}

fn agreed(result: &str) -> bool {
    result.trim().to_ascii_lowercase().starts_with("agree")
}

/// Sent back: to the previous level, a chosen level or the subcontractor.
fn returned(result: &str) -> bool {
    let r = result.trim().to_ascii_lowercase();
    r.contains("reject") || r.contains("previous") || r.contains("submitter") || r.contains("specified")
}

fn pr_issued(op: &str) -> bool {
    let o = op.trim();
    o.starts_with("Automatic PR issuance succeeded") || o.starts_with("Mannul PR issuance succeeded") || o.starts_with("Manual PR issuance succeeded")
}

fn completed(op: &str) -> bool {
    op.trim().eq_ignore_ascii_case("Completed")
}

/// "Andre Luis Simioni 00819335" → "Andre Simioni".
pub fn short_person(p: &str) -> String {
    let name = store::person_name(p);
    let words: Vec<&str> = name.split_whitespace().collect();
    match words.len() {
        0 => String::new(),
        1 | 2 => words.join(" "),
        _ => format!("{} {}", words[0], words[words.len() - 1]),
    }
}

/// One step a VO went through: when, and who did it.
#[derive(Clone, Debug, PartialEq)]
pub struct Passage {
    pub at: i64,
    pub by: String,
}

/// When the VO passed each step of FLOW: the last approval at each level, the PR, the PO.
/// Only the steps before the VO's current one are meaningful (a VO sent back keeps older approvals).
pub fn passages(vo: &Vo) -> [Option<Passage>; 9] {
    let mut out: [Option<Passage>; 9] = Default::default();
    for op in vo.ops.iter().filter(|o| o.at > 0) {
        let name = op.op.trim();
        if let Some(n) = level_of_op(name) {
            if agreed(&op.result) {
                out[n - 1] = Some(Passage { at: op.at, by: store::person_name(&op.operator) });
            }
        } else if pr_issued(name) {
            out[6] = Some(Passage { at: op.at, by: if name.starts_with("Automatic") { "Automática".into() } else { "Manual".into() } });
        } else if completed(name) {
            if out[6].is_none() {
                out[6] = Some(Passage { at: op.at, by: String::new() });
            }
            out[7] = Some(Passage { at: op.at, by: String::new() });
            out[8] = Some(Passage { at: op.at, by: String::new() });
        }
    }
    if out[8].is_none() && Stage::of(vo) == Stage::Done && vo.done_at > 0 {
        out[7] = Some(Passage { at: vo.done_at, by: String::new() });
        out[8] = Some(Passage { at: vo.done_at, by: String::new() });
    }
    out
}

// ---------------- the numbers ----------------

/// How a VO ended up, for the stacked charts. Order = stacking order, bottom to top.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Done,
    Open,
    Cancelled,
}

pub const OUTCOMES: [Outcome; 3] = [Outcome::Done, Outcome::Open, Outcome::Cancelled];

impl Outcome {
    pub fn of(vo: &Vo) -> Outcome {
        match Stage::of(vo) {
            Stage::Done => Outcome::Done,
            Stage::Closed => Outcome::Cancelled,
            _ => Outcome::Open,
        }
    }
    pub fn idx(self) -> usize {
        self as usize
    }
    pub fn label(self) -> &'static str {
        match self {
            Outcome::Done => "Concluídas",
            Outcome::Open => "Em andamento",
            Outcome::Cancelled => "Canceladas",
        }
    }
}

/// One step of the flow, as the history shows it.
#[derive(Clone, Default, Debug)]
pub struct StepRow {
    /// Role at the level (PCM, PM, TD...), when known.
    pub role: String,
    /// Who decides most often (approval levels only).
    pub approver: String,
    /// Median time to leave the step, in seconds.
    pub median: Option<i64>,
    /// Times measured (decisions at the level; PRs or POs issued).
    pub n: usize,
    /// Times the VO was sent back at this level.
    pub returns: usize,
    /// Open VOs at the step now, and how many of them are late.
    pub now: usize,
    pub late_now: usize,
}

impl StepRow {
    /// "PCM", or the usual approver when the role is unknown.
    pub fn who(&self) -> String {
        if !self.role.is_empty() {
            self.role.clone()
        } else {
            short_person(&self.approver)
        }
    }
}

#[derive(Clone, Default, Debug)]
pub struct SupplierRow {
    pub name: String,
    pub counts: [usize; 3],
    /// Median days from the first submission to the PO (completed VOs).
    pub median: Option<i64>,
    /// Completed within the total SLA, out of completed.
    pub within: (usize, usize),
    pub late_now: usize,
}

impl SupplierRow {
    pub fn total(&self) -> usize {
        self.counts.iter().sum()
    }
}

/// Weekly (or monthly, for long spans) bucket of first submissions.
#[derive(Clone, Debug)]
pub struct Bucket {
    pub label: String,
    pub counts: [usize; 3],
}

#[derive(Clone, Debug)]
pub struct HistBin {
    pub label: String,
    pub n: usize,
    /// Past the total SLA.
    pub over: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Period {
    D30,
    D90,
    All,
}

impl Period {
    pub fn since(self, now: i64) -> i64 {
        match self {
            Period::D30 => now - 30 * DAY,
            Period::D90 => now - 90 * DAY,
            Period::All => i64::MIN,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Sla {
    pub me_h: u32,
    pub stage_h: u32,
    pub total_d: u32,
}

#[derive(Default, Debug)]
pub struct Insight {
    /// VOs in the period (by first submission).
    pub n: usize,
    pub counts: [usize; 3],
    /// Median days from the first submission to the PO, completed VOs.
    pub total_median: Option<i64>,
    pub within: (usize, usize),
    /// The user's median time to decide at their level, and how many decisions.
    pub my_median: Option<i64>,
    pub my_n: usize,
    pub buckets: Vec<Bucket>,
    pub weekly: bool,
    /// Open VOs in the flow now (whatever the period): on time, near, late.
    pub open_sla: [usize; 3],
    pub hist: Vec<HistBin>,
    /// FLOW minus Done: N1..N6, PR, PO.
    pub steps: Vec<StepRow>,
    pub suppliers: Vec<SupplierRow>,
    pub reasons: Vec<(String, usize)>,
    pub items: Vec<(String, usize)>,
}

fn median(v: &mut [i64]) -> Option<i64> {
    if v.is_empty() {
        return None;
    }
    v.sort_unstable();
    let m = v.len() / 2;
    Some(if v.len() % 2 == 1 { v[m] } else { (v[m - 1] + v[m]) / 2 })
}

fn most<'a>(m: &'a HashMap<String, usize>) -> Option<&'a String> {
    m.iter().max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0))).map(|(k, _)| k)
}

/// Worst of the stage SLA and the total SLA, for an open VO in the flow.
pub fn sla_state(vo: &Vo, now: i64, sla: Sla) -> SlaState {
    let a = vo.sla(now, sla.me_h, sla.stage_h).state;
    let b = vo.total(now, sla.total_d).state;
    let rank = |s: SlaState| match s {
        SlaState::Late => 3,
        SlaState::Near => 2,
        SlaState::Ok => 1,
        SlaState::Done => 0,
    };
    if rank(a) >= rank(b) {
        a
    } else {
        b
    }
}

/// Local day number (days since 1970-01-01 in local time).
fn local_day(t: i64, off: i64) -> i64 {
    (t + off).div_euclid(DAY)
}

fn civil(day: i64) -> (i32, u32, u32) {
    // Howard Hinnant's civil_from_days.
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    ((if m <= 2 { y + 1 } else { y }) as i32, m, d)
}

/// Everything the Análises tab shows. `off` is the local clock offset (seconds ahead of UTC).
pub fn compute(all: &[Vo], period: Period, now: i64, off: i64, me: &Me, sla: Sla) -> Insight {
    let since = period.since(now);
    let vos: Vec<&Vo> = all.iter().filter(|v| v.started() >= since).collect();
    let mut out = Insight { n: vos.len(), ..Default::default() };

    // Per step: durations, approvers, roles, returns.
    let mut durs: Vec<Vec<i64>> = vec![Vec::new(); OPEN_STEPS];
    let mut approvers: Vec<HashMap<String, usize>> = vec![HashMap::new(); LEVELS];
    let mut roles: Vec<HashMap<String, usize>> = vec![HashMap::new(); LEVELS];
    let mut returns = [0usize; LEVELS];
    let mut mine: Vec<i64> = Vec::new();
    let mut totals: Vec<i64> = Vec::new();
    let mut sup: HashMap<String, (SupplierRow, Vec<i64>)> = HashMap::new();
    let mut reasons: HashMap<String, usize> = HashMap::new();
    let mut items: HashMap<String, usize> = HashMap::new();
    let limit = sla.total_d.max(1) as i64 * DAY;

    for vo in &vos {
        let oc = Outcome::of(vo);
        out.counts[oc.idx()] += 1;
        let name = if vo.subcon.trim().is_empty() { "(sem subcontratada)".to_string() } else { vo.subcon.trim().to_string() };
        let (row, sup_totals) = sup.entry(name.clone()).or_insert_with(|| (SupplierRow { name, ..Default::default() }, Vec::new()));
        row.counts[oc.idx()] += 1;
        if oc == Outcome::Done && vo.done_at > 0 {
            let t = (vo.done_at - vo.started()).max(0);
            totals.push(t);
            sup_totals.push(t);
            row.within.1 += 1;
            out.within.1 += 1;
            if t <= limit {
                row.within.0 += 1;
                out.within.0 += 1;
            }
        }
        if !vo.reason.trim().is_empty() {
            *reasons.entry(vo.reason.trim().to_string()).or_default() += 1;
        }
        if !vo.item.trim().is_empty() {
            *items.entry(vo.item.trim().to_string()).or_default() += 1;
        }
        if let Stage::Level(n) = Stage::of(vo) {
            if !vo.role.trim().is_empty() {
                *roles[lvl(n)].entry(vo.role.trim().to_string()).or_default() += 1;
            }
        }

        // Walk the log: time from the previous step to each decision.
        let mut ops: Vec<&store::Op> = vo.ops.iter().filter(|o| o.at > 0).collect();
        ops.sort_by_key(|o| o.at);
        let mut prev: Option<i64> = None;
        let mut approved: Option<i64> = None;
        let mut pr_at: Option<i64> = None;
        for op in ops {
            let name = op.op.trim();
            if let Some(n) = level_of_op(name) {
                if let Some(p) = prev {
                    durs[n - 1].push(op.at - p);
                    if me.is(&op.operator) {
                        mine.push(op.at - p);
                    }
                }
                if agreed(&op.result) {
                    *approvers[n - 1].entry(op.operator.trim().to_string()).or_default() += 1;
                    approved = Some(op.at);
                } else if returned(&op.result) {
                    returns[n - 1] += 1;
                }
                prev = Some(op.at);
            } else if pr_issued(name) {
                if let Some(a) = approved {
                    durs[6].push(op.at - a);
                }
                pr_at = Some(op.at);
                prev = Some(op.at);
            } else if completed(name) {
                match (pr_at, approved) {
                    (Some(p), _) => durs[7].push(op.at - p),
                    // No "PR issued" in the log (manual PR): the whole purchase counts as PR.
                    (None, Some(a)) => durs[6].push(op.at - a),
                    _ => {}
                }
                prev = Some(op.at);
            } else if name.eq_ignore_ascii_case("Submit") {
                prev = Some(op.at);
            }
            // System noise (WBS, "PR issuing...") does not move `prev`.
        }
    }

    out.total_median = median(&mut totals);
    out.my_n = mine.len();
    out.my_median = median(&mut mine);

    // Steps N1..N6, PR, PO.
    for i in 0..OPEN_STEPS {
        let mut row = StepRow { n: durs[i].len(), median: median(&mut durs[i]), ..Default::default() };
        if i < LEVELS {
            row.role = most(&roles[i]).cloned().unwrap_or_else(|| KNOWN_ROLES[i].to_string());
            row.approver = most(&approvers[i]).map(|p| store::person_name(p)).unwrap_or_default();
            row.returns = returns[i];
        }
        out.steps.push(row);
    }

    // Open VOs now: whatever the period, the flow is the flow.
    for vo in all.iter().filter(|v| v.counts()) {
        let st = sla_state(vo, now, sla);
        let late = st == SlaState::Late;
        match st {
            SlaState::Late => out.open_sla[2] += 1,
            SlaState::Near => out.open_sla[1] += 1,
            _ => out.open_sla[0] += 1,
        }
        if let Some(p) = Stage::of(vo).pos().filter(|&p| p < OPEN_STEPS) {
            out.steps[p].now += 1;
            out.steps[p].late_now += late as usize;
        }
        if late {
            if let Some((row, _)) = sup.get_mut(vo.subcon.trim()) {
                row.late_now += 1;
            }
        }
    }

    // Suppliers, biggest first.
    let mut suppliers: Vec<SupplierRow> = sup
        .into_values()
        .map(|(mut row, mut t)| {
            row.median = median(&mut t);
            row
        })
        .collect();
    suppliers.sort_by(|a, b| b.total().cmp(&a.total()).then_with(|| a.name.cmp(&b.name)));
    out.suppliers = suppliers;

    let ranked = |m: HashMap<String, usize>| {
        let mut v: Vec<(String, usize)> = m.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v
    };
    out.reasons = ranked(reasons);
    out.items = ranked(items);

    // Total duration of completed VOs, in bins of a quarter of the SLA (4 inside, 2 past, then the rest).
    let w = (sla.total_d.max(4) as i64 / 4).max(1);
    let mut bins = vec![0usize; 7];
    for t in &totals {
        let d = t / DAY;
        bins[((d / w) as usize).min(6)] += 1;
    }
    out.hist = (0..7)
        .map(|i| HistBin {
            label: if i < 6 { format!("{}–{}", i as i64 * w, (i as i64 + 1) * w) } else { format!("{}+", 6 * w) },
            n: bins[i],
            over: i >= 4,
        })
        .collect();

    // First submissions per week (Monday), or per month past 26 weeks.
    let starts: Vec<(i64, Outcome)> = vos.iter().map(|v| (v.started(), Outcome::of(v))).collect();
    if let Some(first) = starts.iter().map(|s| s.0).min() {
        let monday = |t: i64| {
            let d = local_day(t, off);
            d - (d + 3).rem_euclid(7)
        };
        let (a, b) = (monday(first), monday(now.max(first)));
        let weeks = ((b - a) / 7 + 1) as usize;
        if weeks <= 26 {
            out.weekly = true;
            out.buckets = (0..weeks)
                .map(|i| {
                    let day = a + 7 * i as i64;
                    let (_, m, d) = civil(day);
                    Bucket { label: format!("{d:02}/{m:02}"), counts: [0; 3] }
                })
                .collect();
            for (t, oc) in &starts {
                let i = ((monday(*t) - a) / 7) as usize;
                if let Some(bk) = out.buckets.get_mut(i) {
                    bk.counts[oc.idx()] += 1;
                }
            }
        } else {
            let month = |t: i64| {
                let (y, m, _) = civil(local_day(t, off));
                y as i64 * 12 + m as i64 - 1
            };
            let (a, b) = (month(first), month(now.max(first)));
            out.buckets = (a..=b)
                .map(|k| {
                    let (y, m) = (k / 12, k % 12 + 1);
                    Bucket { label: format!("{m:02}/{:02}", y % 100), counts: [0; 3] }
                })
                .collect();
            for (t, oc) in &starts {
                if let Some(bk) = out.buckets.get_mut((month(*t) - a) as usize) {
                    bk.counts[oc.idx()] += 1;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vo::store::Op;

    fn op(at: i64, name: &str, who: &str, result: &str) -> Op {
        Op { at, op: name.into(), operator: who.into(), result: result.into(), comment: String::new() }
    }

    fn vo(level: &str, status: &str, ops: Vec<Op>) -> Vo {
        Vo { no: "1".into(), level: level.into(), status: status.into(), ops, subcon: "ACME".into(), ..Default::default() }
    }

    #[test]
    fn stages_by_level() {
        assert_eq!(Stage::of(&vo("Change Request Approval1", "WAITING_VO_APPROVE", vec![])), Stage::Level(1));
        assert_eq!(Stage::of(&vo("Change Request Approval4", "WAITING_VO_APPROVE", vec![])), Stage::Level(4));
        assert_eq!(Stage::of(&vo("PO Generation", "COMPLETED", vec![])), Stage::Done);
        assert_eq!(Stage::of(&vo("Change Request Submission", "CANCELLED", vec![])), Stage::Closed);
        assert_eq!(Stage::Level(6).pos(), Some(5));
        assert_eq!(level_of_op("Level-3Approval"), Some(3));
        assert_eq!(level_of_op("Level-9Approval"), None);
    }

    #[test]
    fn step_times_and_passages() {
        let h = 3600;
        let ops = vec![
            op(0 * h + 1, "Submit", "Sub", "submit"),
            op(10 * h + 1, "Level-1Approval", "Gabriel Vicente Bonatto 50055554", "Agreed"),
            op(30 * h + 1, "Level-2Approval", "Andre Luis Simioni 00819335", "agree"),
            op(40 * h + 1, "Level-3Approval", "Marcos Paulo da Silva 00746974", "Reject to Previous Level"),
            op(44 * h + 1, "Level-2Approval", "Andre Luis Simioni 00819335", "agree"),
            op(50 * h + 1, "Level-3Approval", "Marcos Paulo da Silva 00746974", "agree"),
            op(51 * h + 1, "Level-4Approval", "X Y 1", "agree"),
            op(51 * h + 1, "WBS Create", "WBS", "Release Successful"),
            op(52 * h + 1, "Level-5Approval", "X Y 1", "agree"),
            op(52 * h + 1, "Level-6Approval", "X Y 1", "agree"),
            op(60 * h + 1, "Mannul PR issuing...", "System", ""),
            op(70 * h + 1, "Completed", "System", ""),
        ];
        let mut v = vo("PO Generation", "COMPLETED", ops);
        v.done_at = 70 * h + 1;
        let p = passages(&v);
        assert_eq!(p[1].as_ref().unwrap().at, 44 * h + 1);
        assert_eq!(p[2].as_ref().unwrap().by, "Marcos Paulo da Silva");
        assert_eq!(p[8].as_ref().unwrap().at, 70 * h + 1);
        let me = Me::new("Gabriel Vicente Bonatto 50055554");
        let ins = compute(&[v], Period::All, 100 * h, 0, &me, Sla { me_h: 24, stage_h: 48, total_d: 20 });
        assert_eq!(ins.steps[0].median, Some(10 * h));
        assert_eq!(ins.steps[1].n, 2);
        assert_eq!(ins.steps[2].returns, 1);
        assert_eq!(ins.steps[2].approver, "Marcos Paulo da Silva");
        // No "PR issued": approval to completion counts as PR.
        assert_eq!(ins.steps[6].median, Some(18 * h));
        assert_eq!(ins.my_median, Some(10 * h));
        assert_eq!(ins.counts, [1, 0, 0]);
        assert_eq!(ins.within, (1, 1));
        assert_eq!(ins.suppliers[0].name, "ACME");
    }

    #[test]
    fn civil_dates() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(crate::vo::sys::days_from_civil(2026, 12, 14)), (2026, 12, 14));
    }
}
