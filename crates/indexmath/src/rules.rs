//! The rule an index is published from.
//!
//! A rule is stored on Solana as canonical JSON: minified, keys in the
//! order of the structs below, lists sorted, empty parts left out. One
//! meaning has one byte string, so two people who compose the same rule
//! publish the same bytes. The program stores the text verbatim and
//! enforces only the typed parameters ([`Rule::params`]).
//!
//! ```json
//! {"v":1,"universe":{"categories":["artificial-intelligence"]},
//!  "filter":{"sellable_min":5000,"pool_age_h_min":72},
//!  "select":{"by":"sellable","top":20},"weight":{"by":"sellable","cap_bps":2500},"impact_bps":200}
//! ```

use serde::{Deserialize, Serialize};

use crate::{depth, BPS, MAX_CONSTITUENTS, MIN_CONSTITUENTS};

pub const RULE_VERSION: u8 = 1;
/// What the on-chain `IndexSpec` has room for.
pub const MAX_RULE_BYTES: usize = 510;
pub const MIN_IMPACT_BPS: u16 = 50;
pub const MAX_IMPACT_BPS: u16 = 500;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum By {
    Sellable,
    MarketCap,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Check {
    NoHoneypot,
}

/// New launches from the pool screener, up to this age.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Megafilter {
    pub age_h_max: u32,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Universe {
    /// CoinGecko category ids.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub megafilter: Option<Megafilter>,
    /// Mints added to the universe whatever their category.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub include: Vec<String>,
    /// Mints never included.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Filter {
    /// Dollars of sellable value a token needs to enter. It leaves below
    /// half of this.
    pub sellable_min: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fdv_min: Option<u64>,
    pub pool_age_h_min: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<Check>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Select {
    pub by: By,
    pub top: u8,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Weight {
    pub by: By,
    pub cap_bps: u16,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub v: u8,
    pub universe: Universe,
    pub filter: Filter,
    pub select: Select,
    pub weight: Weight,
    pub impact_bps: u16,
}

/// The parameters the program checks and stores as numbers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Params {
    pub min_n: u8,
    pub top_n: u8,
    pub cap_bps: u16,
    pub impact_bps: u16,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuleError {
    /// Not JSON, an unknown key, or a value of the wrong type.
    Json(String),
    Version,
    /// No category, no screener and no included mint.
    EmptyUniverse,
    /// A category that is not a lowercase slug.
    Category(String),
    /// Not a base58 address.
    Mint(String),
    /// A mint both included and excluded.
    Conflict(String),
    /// `select.top` outside 5..=25.
    Top,
    /// `weight.cap_bps` above 10,000, or too low for `top` constituents
    /// to reach 100%.
    Cap,
    /// `impact_bps` outside 50..=500.
    Impact,
    /// `filter.sellable_min` under the method's floor.
    SellableMin,
    /// `filter.pool_age_h_min` under the method's floor.
    PoolAge,
    /// Longer than [`MAX_RULE_BYTES`] in canonical form.
    TooLong(usize),
}

fn is_slug(text: &str) -> bool {
    (1..=64).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn is_mint(text: &str) -> bool {
    const ALPHABET: &str = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    (32..=44).contains(&text.len()) && text.chars().all(|c| ALPHABET.contains(c))
}

fn tidy<T: Ord>(list: &mut Vec<T>) {
    list.sort();
    list.dedup();
}

impl Rule {
    /// Parses and checks a rule. Lists come back sorted and without
    /// duplicates, so equal rules compare equal.
    pub fn parse(text: &str) -> Result<Self, RuleError> {
        let rule: Rule =
            serde_json::from_str(text).map_err(|error| RuleError::Json(error.to_string()))?;
        rule.checked()
    }

    /// Normalises the lists and checks every bound.
    pub fn checked(mut self) -> Result<Self, RuleError> {
        tidy(&mut self.universe.categories);
        tidy(&mut self.universe.include);
        tidy(&mut self.universe.exclude);
        tidy(&mut self.filter.checks);

        if self.v != RULE_VERSION {
            return Err(RuleError::Version);
        }
        let universe = &self.universe;
        if universe.categories.is_empty()
            && universe.megafilter.is_none()
            && universe.include.is_empty()
        {
            return Err(RuleError::EmptyUniverse);
        }
        if let Some(bad) = universe.categories.iter().find(|c| !is_slug(c)) {
            return Err(RuleError::Category(bad.clone()));
        }
        if let Some(bad) = universe
            .include
            .iter()
            .chain(&universe.exclude)
            .find(|m| !is_mint(m))
        {
            return Err(RuleError::Mint(bad.clone()));
        }
        if let Some(both) = universe
            .include
            .iter()
            .find(|m| universe.exclude.contains(m))
        {
            return Err(RuleError::Conflict(both.clone()));
        }
        let top = usize::from(self.select.top);
        if !(MIN_CONSTITUENTS..=MAX_CONSTITUENTS).contains(&top) {
            return Err(RuleError::Top);
        }
        let cap = u32::from(self.weight.cap_bps);
        if cap > BPS || cap * u32::from(self.select.top) < BPS {
            return Err(RuleError::Cap);
        }
        if !(MIN_IMPACT_BPS..=MAX_IMPACT_BPS).contains(&self.impact_bps) {
            return Err(RuleError::Impact);
        }
        if (self.filter.sellable_min as f64) < depth::ENTER_USD {
            return Err(RuleError::SellableMin);
        }
        if f64::from(self.filter.pool_age_h_min) < depth::SEASONING_HOURS {
            return Err(RuleError::PoolAge);
        }
        let length = self.canonical().len();
        if length > MAX_RULE_BYTES {
            return Err(RuleError::TooLong(length));
        }
        Ok(self)
    }

    /// The bytes stored on chain.
    pub fn canonical(&self) -> String {
        serde_json::to_string(self).expect("a rule is plain data")
    }

    /// The fewest constituents the index can hold: 5, or as many as it
    /// takes for weights at the cap to reach 100%.
    pub fn min_constituents(&self) -> u8 {
        let needed = BPS.div_ceil(u32::from(self.weight.cap_bps).max(1));
        needed.max(MIN_CONSTITUENTS as u32) as u8
    }

    pub fn params(&self) -> Params {
        Params {
            min_n: self.min_constituents(),
            top_n: self.select.top,
            cap_bps: self.weight.cap_bps,
            impact_bps: self.impact_bps,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example in the plan: already canonical.
    const SHORT: &str = r#"{"v":1,"universe":{"categories":["artificial-intelligence"]},"filter":{"sellable_min":5000,"pool_age_h_min":72},"select":{"by":"sellable","top":20},"weight":{"by":"sellable","cap_bps":2500},"impact_bps":200}"#;

    /// The example in the design, with every optional part and whitespace.
    const FULL: &str = r#"{"v":1,"universe":{"categories":["artificial-intelligence"],"megafilter":{"age_h_max":720},"include":[],"exclude":[]},
 "filter":{"sellable_min":5000,"fdv_min":1000000,"pool_age_h_min":72,"checks":["no_honeypot"]},
 "select":{"by":"sellable","top":20},"weight":{"by":"sellable","cap_bps":2500},"impact_bps":200}"#;

    const MINT_A: &str = "DezXAZ8z7PnrnRJjz3wXBoRgixCa6xjnB7YaB1pPB263";
    const MINT_B: &str = "EKpQGSJtjMFqKZ9KQanSqYXRcF8fBopzLHYxdM65zcjm";

    #[test]
    fn a_canonical_rule_round_trips_byte_for_byte() {
        let rule = Rule::parse(SHORT).unwrap();
        assert_eq!(rule.canonical(), SHORT);
        assert_eq!(Rule::parse(&rule.canonical()).unwrap(), rule);
        assert_eq!(
            rule.params(),
            Params {
                min_n: 5,
                top_n: 20,
                cap_bps: 2_500,
                impact_bps: 200
            }
        );
    }

    #[test]
    fn whitespace_empty_lists_and_order_do_not_change_the_canonical_form() {
        let rule = Rule::parse(FULL).unwrap();
        let canonical = rule.canonical();
        assert_eq!(
            canonical,
            r#"{"v":1,"universe":{"categories":["artificial-intelligence"],"megafilter":{"age_h_max":720}},"filter":{"sellable_min":5000,"fdv_min":1000000,"pool_age_h_min":72,"checks":["no_honeypot"]},"select":{"by":"sellable","top":20},"weight":{"by":"sellable","cap_bps":2500},"impact_bps":200}"#
        );
        // Canonical text is a fixed point.
        assert_eq!(Rule::parse(&canonical).unwrap().canonical(), canonical);

        // Keys in another order, lists unsorted and repeated: same bytes.
        let shuffled = format!(
            r#"{{"impact_bps":200,"weight":{{"cap_bps":2500,"by":"sellable"}},"select":{{"top":20,"by":"sellable"}},
               "filter":{{"pool_age_h_min":72,"sellable_min":5000}},
               "universe":{{"exclude":["{MINT_B}","{MINT_A}","{MINT_B}"],"categories":["solana-meme-coins","artificial-intelligence","solana-meme-coins"]}},"v":1}}"#
        );
        let sorted = format!(
            r#"{{"v":1,"universe":{{"categories":["artificial-intelligence","solana-meme-coins"],"exclude":["{MINT_A}","{MINT_B}"]}},"filter":{{"sellable_min":5000,"pool_age_h_min":72}},"select":{{"by":"sellable","top":20}},"weight":{{"by":"sellable","cap_bps":2500}},"impact_bps":200}}"#
        );
        assert_eq!(Rule::parse(&shuffled).unwrap().canonical(), sorted);
        assert_eq!(Rule::parse(&shuffled), Rule::parse(&sorted));
    }

    fn with(change: impl FnOnce(&mut Rule)) -> Result<Rule, RuleError> {
        let mut rule = Rule::parse(SHORT).unwrap();
        change(&mut rule);
        rule.checked()
    }

    #[test]
    fn every_bound_is_checked() {
        assert_eq!(with(|r| r.v = 2), Err(RuleError::Version));
        assert_eq!(
            with(|r| r.universe.categories.clear()),
            Err(RuleError::EmptyUniverse)
        );
        assert_eq!(
            with(|r| r.universe.categories = vec!["AI Agents".into()]),
            Err(RuleError::Category("AI Agents".into()))
        );
        assert_eq!(
            with(|r| r.universe.include = vec!["not-a-mint".into()]),
            Err(RuleError::Mint("not-a-mint".into()))
        );
        assert_eq!(
            with(|r| {
                r.universe.include = vec![MINT_A.into()];
                r.universe.exclude = vec![MINT_A.into()];
            }),
            Err(RuleError::Conflict(MINT_A.into()))
        );
        for top in [0, 4, 26, 255] {
            assert_eq!(with(|r| r.select.top = top), Err(RuleError::Top));
        }
        // Twenty constituents at 4.99% reach only 99.8%.
        assert_eq!(with(|r| r.weight.cap_bps = 499), Err(RuleError::Cap));
        assert_eq!(with(|r| r.weight.cap_bps = 10_001), Err(RuleError::Cap));
        assert!(with(|r| r.weight.cap_bps = 500).is_ok());
        for impact in [49, 501] {
            assert_eq!(with(|r| r.impact_bps = impact), Err(RuleError::Impact));
        }
        assert!(with(|r| r.impact_bps = 50).is_ok() && with(|r| r.impact_bps = 500).is_ok());
        assert_eq!(
            with(|r| r.filter.sellable_min = 4_999),
            Err(RuleError::SellableMin)
        );
        assert_eq!(
            with(|r| r.filter.pool_age_h_min = 71),
            Err(RuleError::PoolAge)
        );
    }

    #[test]
    fn a_universe_can_come_from_any_one_source() {
        assert!(with(|r| {
            r.universe.categories.clear();
            r.universe.megafilter = Some(Megafilter { age_h_max: 720 });
        })
        .is_ok());
        assert!(with(|r| {
            r.universe.categories.clear();
            r.universe.include = vec![MINT_A.into()];
        })
        .is_ok());
    }

    #[test]
    fn the_minimum_follows_the_cap() {
        let min = |cap: u16, top: u8| {
            with(|r| {
                r.weight.cap_bps = cap;
                r.select.top = top;
            })
            .unwrap()
            .min_constituents()
        };
        assert_eq!(min(10_000, 5), 5);
        assert_eq!(min(2_500, 20), 5);
        assert_eq!(min(1_500, 20), 7);
        assert_eq!(min(1_000, 25), 10);
        assert_eq!(min(400, 25), 25);
    }

    #[test]
    fn malformed_json_and_unknown_keys_are_refused() {
        for text in [
            "",
            "{}",
            "[]",
            &SHORT.replace("\"v\":1", "\"v\":1,\"extra\":true"),
            &SHORT.replace("\"top\":20", "\"top\":20.5"),
            &SHORT.replace("\"top\":20", "\"top\":-1"),
            &SHORT.replace("\"by\":\"sellable\",\"top\"", "\"by\":\"volume\",\"top\""),
            &SHORT.replace("\"sellable_min\":5000,", ""),
        ] {
            assert!(
                matches!(Rule::parse(text), Err(RuleError::Json(_))),
                "{text}"
            );
        }
    }

    #[test]
    fn a_rule_longer_than_the_account_has_room_for_is_refused() {
        // Each mint costs 47 bytes; the fixed part is about 210.
        let mints: Vec<String> = (1..=9).map(|i| format!("{i}{}", &MINT_A[1..])).collect();
        let fits = with(|r| r.universe.exclude = mints[..6].to_vec()).unwrap();
        assert!(fits.canonical().len() <= MAX_RULE_BYTES);
        match with(|r| r.universe.exclude = mints.clone()) {
            Err(RuleError::TooLong(length)) => assert!(length > MAX_RULE_BYTES),
            other => panic!("expected TooLong, got {other:?}"),
        }
    }
}
