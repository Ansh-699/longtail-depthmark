//! Who gets in, and what the loops remember between passes.
//!
//! `CreateIndex` is permissionless, so the service decides which indices it
//! keeps alive: the pinned ones, and visitors' indices while there is room
//! (`run::served`). Room is two things, both counted here: a place in the
//! served set, and board slots for the tokens nobody prices yet.
//!
//! Nothing here is stored. After a restart the chain says what is active,
//! and a draft that lost its admission gets one measurement if the sponsor
//! paid for it (`run::admit_drafts`).

use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
};

use feed_kit::solana::Pubkey;
use indexmath::rules::{Params, Rule};

use crate::{history::Point, snapshot::Snapshot};

/// How long an admitted rule's snapshot is kept for its draft to arrive:
/// longer than a preview lives (600 s), because signing and landing a
/// `CreateIndex` takes a visitor a while.
pub const ADMISSION_TTL_S: u64 = 1_800;
/// What `/v1/admit` trusts of the last chain read: older than this the
/// loop is failing or has not started, and nothing is admitted.
pub const CAPACITY_MAX_AGE_S: u64 = 60;
/// The calls a preview is counted at before it runs. What it really made
/// replaces this afterwards.
pub const PREVIEW_RESERVE: u64 = 200;
/// The fewest calls an hour previews get, unless the month's spare calls
/// are spent: enough for one new sector.
pub const PREVIEW_FLOOR: u64 = 300;

const HOUR_S: u64 = 3_600;
const MONTH_S: u64 = 30 * 24 * HOUR_S;

/// A rule the service agreed to activate for `creator`, with the snapshot
/// its first weights come from.
#[derive(Clone)]
pub struct Admission {
    /// The canonical rule.
    pub rule: String,
    /// Base58. Another wallet's draft of the same rule is not this one.
    pub creator: String,
    /// Unix seconds.
    pub expires_at: u64,
    pub snapshot: Snapshot,
    pub history: Vec<Point>,
    /// The draft it is for, once one has arrived: the first of this rule
    /// and creator. One admission activates one index.
    pub index: Option<u32>,
    /// Its `SetWeights` landed. Until Solana shows the index active the
    /// admission stays, so the draft is not taken for a stranded one.
    pub sent: bool,
}

impl Admission {
    /// The mints its weights name, in base58.
    pub fn mints(&self) -> Vec<String> {
        self.snapshot
            .selection
            .constituents
            .iter()
            .map(|chosen| chosen.mint.clone())
            .collect()
    }

    fn is(&self, rule: &str, creator: &str) -> bool {
        self.rule == rule && self.creator == creator
    }
}

/// The admissions that have not expired or been used. Each holds a place
/// and its board slots until then, so two visitors are not both told yes
/// to the last place.
#[derive(Default)]
pub struct Admissions(Mutex<Vec<Admission>>);

impl Admissions {
    /// Admits `rule` for `creator` until `now + ADMISSION_TTL_S`, in place
    /// of an earlier admission of the same pair that no draft has taken.
    /// Returns the expiry.
    pub fn pin(
        &self,
        rule: String,
        creator: String,
        snapshot: Snapshot,
        history: Vec<Point>,
        now: u64,
    ) -> u64 {
        let expires_at = now + ADMISSION_TTL_S;
        let mut list = self.0.lock().expect("admission lock");
        list.retain(|a| a.expires_at > now && !(a.is(&rule, &creator) && a.index.is_none()));
        list.push(Admission {
            rule,
            creator,
            expires_at,
            snapshot,
            history,
            index: None,
            sent: false,
        });
        expires_at
    }

    /// The pair's admission that no draft has taken yet.
    pub fn get(&self, rule: &str, creator: &str, now: u64) -> Option<Admission> {
        let list = self.0.lock().expect("admission lock");
        list.iter()
            .find(|a| a.expires_at > now && a.is(rule, creator) && a.index.is_none())
            .cloned()
    }

    /// The admission draft `id` activates from: the one it took before,
    /// or the pair's free one, which it takes.
    pub fn claim(&self, rule: &str, creator: &str, id: u32, now: u64) -> Option<Admission> {
        let mut list = self.0.lock().expect("admission lock");
        let live = |a: &Admission| a.expires_at > now && a.is(rule, creator);
        let at = list
            .iter()
            .position(|a| live(a) && a.index == Some(id))
            .or_else(|| list.iter().position(|a| live(a) && a.index.is_none()))?;
        list[at].index = Some(id);
        Some(list[at].clone())
    }

    /// Draft `id`'s first weights landed.
    pub fn sent(&self, id: u32) {
        let mut list = self.0.lock().expect("admission lock");
        for admission in list.iter_mut().filter(|a| a.index == Some(id)) {
            admission.sent = true;
        }
    }

    /// The indices whose weights landed, each with its mints: served in
    /// all but Solana's answer.
    pub fn in_flight(&self) -> Vec<(u32, Vec<String>)> {
        let list = self.0.lock().expect("admission lock");
        list.iter()
            .filter(|a| a.sent)
            .filter_map(|a| Some((a.index?, a.mints())))
            .collect()
    }

    /// Drops the admissions whose index Solana no longer shows as a draft:
    /// used, and counted as served from now on.
    pub fn settle(&self, still_draft: impl Fn(u32) -> bool) {
        let mut list = self.0.lock().expect("admission lock");
        list.retain(|a| !a.sent || a.index.is_some_and(&still_draft));
    }

    /// The mints of every live admission that holds a place (its weights
    /// have not landed), except those `skip` names: one entry a place.
    pub fn reserved(&self, now: u64, skip: impl Fn(&Admission) -> bool) -> Vec<Vec<String>> {
        let list = self.0.lock().expect("admission lock");
        list.iter()
            .filter(|a| a.expires_at > now && !a.sent && !skip(a))
            .map(Admission::mints)
            .collect()
    }

    pub fn purge(&self, now: u64) {
        let mut list = self.0.lock().expect("admission lock");
        list.retain(|a| a.expires_at > now);
    }
}

/// Why an index does not fit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Full {
    /// The served set is full.
    Places,
    /// Its new tokens do not fit the board's free slots.
    Slots,
}

/// The room the last chain read left.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Capacity {
    /// Unix seconds of the read.
    pub read_at: u64,
    /// `MAX_LIVE_INDICES`.
    pub max_live: usize,
    /// Indices served now.
    pub served: usize,
    /// Board slots a new token could take: empty, or held by no index
    /// state and wanted by no served index; less the tokens served indices
    /// are still waiting to be given a slot.
    pub free_slots: usize,
    /// The mints served indices hold (base58): they have a slot, or get
    /// one before anything admitted later.
    pub placed: HashSet<String>,
}

impl Capacity {
    /// Whether an index made of `mints` fits beside what is served and
    /// what `reserved` (the mints of each other live admission) holds.
    pub fn check(&self, mints: &[String], reserved: &[Vec<String>]) -> Result<(), Full> {
        if self.served + reserved.len() >= self.max_live {
            return Err(Full::Places);
        }
        let mut new: HashSet<&String> = HashSet::new();
        for mint in reserved.iter().flatten().chain(mints) {
            if !self.placed.contains(mint) {
                new.insert(mint);
            }
        }
        if new.len() > self.free_slots {
            return Err(Full::Slots);
        }
        Ok(())
    }

    /// An index made of `mints` was activated: it is served from now on.
    pub fn take(&mut self, mints: &[String]) {
        self.served += 1;
        for mint in mints {
            if self.placed.insert(mint.clone()) {
                self.free_slots = self.free_slots.saturating_sub(1);
            }
        }
    }
}

/// The calls previews may spend: `PREVIEW_CALLS_PER_HOUR` if set, else
/// what a month's budget leaves beside the planned polling, spread over
/// its hours, and never less than [`PREVIEW_FLOOR`].
pub fn preview_calls_per_hour(monthly: u64, planned: u64, configured: Option<u64>) -> u64 {
    configured.unwrap_or_else(|| {
        (monthly.saturating_sub(planned) / (MONTH_S / HOUR_S)).max(PREVIEW_FLOOR)
    })
}

/// The calls previews may spend in 30 days: what the budget leaves beside
/// the planned polling. The hourly floor may run ahead of this for a while;
/// it may not take the calls the prices need.
pub fn preview_calls_per_month(monthly: u64, planned: u64) -> u64 {
    monthly.saturating_sub(planned)
}

/// What previews have spent: CoinGecko calls in the current hour and in
/// the current 30 days, by measurement.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PreviewMeter {
    hour: u64,
    used_hour: u64,
    month_start: u64,
    used_month: u64,
}

impl PreviewMeter {
    fn roll(&mut self, now: u64) {
        if self.hour != now / HOUR_S {
            (self.hour, self.used_hour) = (now / HOUR_S, 0);
        }
        if now.saturating_sub(self.month_start) >= MONTH_S {
            (self.month_start, self.used_month) = (now, 0);
        }
    }

    /// `(calls this hour, calls these 30 days)`.
    pub fn used(&mut self, now: u64) -> (u64, u64) {
        self.roll(now);
        (self.used_hour, self.used_month)
    }

    /// Counts a preview at [`PREVIEW_RESERVE`] calls if the hour and the
    /// month both have that much left; false, and nothing counted, if not.
    pub fn reserve(&mut self, now: u64, per_hour: u64, per_month: u64) -> bool {
        self.roll(now);
        let fits = |used: u64, allowed: u64| used.saturating_add(PREVIEW_RESERVE) <= allowed;
        if !fits(self.used_hour, per_hour) || !fits(self.used_month, per_month) {
            return false;
        }
        self.used_hour += PREVIEW_RESERVE;
        self.used_month += PREVIEW_RESERVE;
        true
    }

    /// The preview reserved at `reserved_at` made `calls`: they replace
    /// its reservation.
    pub fn settle(&mut self, reserved_at: u64, now: u64, calls: u64) {
        self.roll(now);
        if reserved_at / HOUR_S == self.hour {
            self.used_hour = self.used_hour.saturating_sub(PREVIEW_RESERVE);
        }
        if reserved_at >= self.month_start {
            self.used_month = self.used_month.saturating_sub(PREVIEW_RESERVE);
        }
        self.charge(now, calls);
    }

    /// Calls made for a visitor without a reservation.
    pub fn charge(&mut self, now: u64, calls: u64) {
        self.roll(now);
        self.used_hour = self.used_hour.saturating_add(calls);
        self.used_month = self.used_month.saturating_add(calls);
    }
}

/// The rule in `text`, if it is one this service can run and the numbers
/// beside it are the ones it implies. A creator controls both the JSON and
/// the instruction's parameters: nothing is paid for, measured or weighted
/// where the two disagree.
pub fn consistent_rule(text: &str, params: Params) -> Option<Rule> {
    let rule = Rule::parse(text).ok()?;
    (rule.params() == params && rule.filter.checks.is_empty() && rule.universe.megafilter.is_none())
        .then_some(rule)
}

/// How long a draft whose first weights landed is left alone while Solana
/// still shows a draft. After that the send is taken for lost.
pub const ACTIVATION_SETTLE_S: u64 = 120;

/// The first wait after a failed send, doubled by each failure after it.
pub const RETRY_BASE_S: u64 = 30;
/// The longest wait between two tries.
pub const RETRY_MAX_S: u64 = 900;

/// When a send that failed may be tried again. `reconcile` runs every few
/// seconds; a transaction Solana refuses must not be offered to it at
/// that rate.
#[derive(Default)]
pub struct Backoff(HashMap<(&'static str, u32), (u64, u32)>);

impl Backoff {
    pub fn ready(&self, what: &'static str, id: u32, now: u64) -> bool {
        self.0.get(&(what, id)).is_none_or(|(next, _)| now >= *next)
    }

    /// The next try is in 30 s, then 60 s, and so on up to 15 minutes.
    pub fn failed(&mut self, what: &'static str, id: u32, now: u64) {
        let (next, failures) = self.0.entry((what, id)).or_default();
        let wait = RETRY_BASE_S
            .saturating_mul(1 << (*failures).min(16))
            .min(RETRY_MAX_S);
        *failures += 1;
        *next = now + wait;
    }

    pub fn landed(&mut self, what: &'static str, id: u32) {
        self.0.remove(&(what, id));
    }
}

/// What the loops remember between passes. Lost at a restart, when the
/// chain is read again and each of these starts over.
#[derive(Default)]
pub struct Notes {
    pub backoff: Backoff,
    /// Visitors' indices this process suspended: the chain may take a
    /// moment to show it, and the same weights would be accepted twice.
    pub suspended: HashSet<u32>,
    /// Drafts whose first weights landed, with the unix time: Solana may
    /// go on showing a draft for a moment, and it is not sent them twice.
    pub activated: HashMap<u32, u64>,
    /// Sponsor-paid drafts this process measured, each once, with what
    /// the draft is waiting for if that did not activate it.
    pub measured: HashMap<u32, &'static str>,
    /// Crank addresses seen empty or cancelled. A state keeps naming its
    /// last crank; an address at a spent nonce is never used again.
    pub gone: HashSet<Pubkey>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mints(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    fn capacity(served: usize, free_slots: usize, placed: &[&str]) -> Capacity {
        Capacity {
            read_at: 0,
            max_live: 5,
            served,
            free_slots,
            placed: mints(placed).into_iter().collect(),
        }
    }

    #[test]
    fn an_index_needs_a_place_and_slots_for_its_new_tokens() {
        // Four served of five, three slots free, A and B already priced.
        let room = capacity(4, 3, &["A", "B"]);
        assert_eq!(room.check(&mints(&["A", "B", "C", "D", "E"]), &[]), Ok(()));
        assert_eq!(
            room.check(&mints(&["A", "C", "D", "E", "F"]), &[]),
            Err(Full::Slots)
        );
        // A token an index already holds takes no slot, however many hold it.
        assert_eq!(
            capacity(4, 0, &["A", "B"]).check(&mints(&["A", "B"]), &[]),
            Ok(())
        );
        // Another admission holds the last place, whatever its tokens.
        assert_eq!(room.check(&mints(&["A"]), &[vec![]]), Err(Full::Places));
        assert_eq!(capacity(5, 99, &[]).check(&[], &[]), Err(Full::Places));
        // And its tokens' slots: C is counted once.
        let room = capacity(3, 3, &["A", "B"]);
        let held = [mints(&["A", "C", "D"])];
        assert_eq!(room.check(&mints(&["C", "E"]), &held), Ok(()));
        assert_eq!(
            room.check(&mints(&["C", "E", "F"]), &held),
            Err(Full::Slots)
        );

        // Activated: one place and two slots fewer, and its tokens placed.
        let mut room = capacity(3, 3, &["A", "B"]);
        room.take(&mints(&["A", "C", "D"]));
        assert_eq!(room, capacity(4, 1, &["A", "B", "C", "D"]));
    }

    #[test]
    fn the_preview_allowance_is_what_the_polling_leaves_and_at_least_a_sector() {
        // Three pinned indices and five places on the 500,000 key: 216,000
        // calls for prices and 162,000 for depth leave 122,000, which is
        // 169 an hour. One new sector needs more: the floor.
        assert_eq!(preview_calls_per_hour(500_000, 378_000, None), 300);
        assert_eq!(preview_calls_per_month(500_000, 378_000), 122_000);
        // A roomier budget gives what it leaves.
        assert_eq!(preview_calls_per_hour(1_500_000, 378_000, None), 1_558);
        // `PREVIEW_CALLS_PER_HOUR` replaces the arithmetic, zero included.
        assert_eq!(preview_calls_per_hour(500_000, 378_000, Some(1_000)), 1_000);
        assert_eq!(preview_calls_per_hour(500_000, 378_000, Some(0)), 0);
        // A budget the polling fills: the floor an hour, and nothing a month.
        assert_eq!(preview_calls_per_hour(378_000, 378_000, None), 300);
        assert_eq!(preview_calls_per_month(378_000, 500_000), 0);
    }

    #[test]
    fn a_preview_is_charged_what_it_made_not_what_was_reserved() {
        let hour = 500 * HOUR_S;
        let mut meter = PreviewMeter::default();
        let unlimited = u64::MAX;
        // 300 an hour: one preview at a time fits its 200.
        assert!(meter.reserve(hour, 300, unlimited));
        assert!(!meter.reserve(hour + 1, 300, unlimited), "two at once");
        // It made 2 calls (the sector was cached): the other 198 come back.
        meter.settle(hour, hour + 5, 2);
        assert_eq!(meter.used(hour + 5), (2, 2));
        // A new sector: 240 calls. The hour then has 58 left, under 200.
        assert!(meter.reserve(hour + 10, 300, unlimited));
        meter.settle(hour + 10, hour + 60, 240);
        assert_eq!(meter.used(hour + 60), (242, 242));
        assert!(!meter.reserve(hour + 61, 300, unlimited));
        // Exactly 200 left is enough; 199 is not.
        assert!(meter.reserve(hour + 62, 442, unlimited));
        meter.settle(hour + 62, hour + 63, 0);
        assert!(!meter.reserve(hour + 64, 441, unlimited));

        // The next hour starts at nothing; the month does not.
        assert_eq!(meter.used(hour + HOUR_S), (0, 242));
        assert!(
            !meter.reserve(hour + HOUR_S, 300, 441),
            "the month is spent"
        );
        assert!(meter.reserve(hour + HOUR_S, 300, 442));
        // A preview that ends in the hour after it began is charged there.
        meter.settle(hour + HOUR_S, hour + 2 * HOUR_S, 30);
        assert_eq!(meter.used(hour + 2 * HOUR_S), (30, 272));
        // A measurement made for a sponsored draft is counted too.
        meter.charge(hour + 2 * HOUR_S, 250);
        assert_eq!(meter.used(hour + 2 * HOUR_S), (280, 522));
        // Thirty days after the first of them the month starts over.
        assert_eq!(meter.used(hour + MONTH_S).1, 0);
        // No allowance at all refuses everything; no limit, nothing.
        assert!(!PreviewMeter::default().reserve(hour, 0, unlimited));
        assert!(PreviewMeter::default().reserve(hour, unlimited, unlimited));
    }

    #[test]
    fn a_failed_send_waits_longer_each_time() {
        let mut backoff = Backoff::default();
        assert!(backoff.ready("activate", 7, 1_000));
        let mut now = 1_000;
        for wait in [30, 60, 120, 240, 480, 900, 900] {
            backoff.failed("activate", 7, now);
            assert!(!backoff.ready("activate", 7, now + wait - 1), "{wait}");
            assert!(backoff.ready("activate", 7, now + wait), "{wait}");
            now += wait;
        }
        // Another index, or another action on this one, does not wait.
        assert!(backoff.ready("activate", 8, 1_000) && backoff.ready("suspend", 7, 1_000));
        // Once it lands the count starts over.
        backoff.landed("activate", 7);
        assert!(backoff.ready("activate", 7, now));
        backoff.failed("activate", 7, now);
        assert!(backoff.ready("activate", 7, now + 30));
    }
}
