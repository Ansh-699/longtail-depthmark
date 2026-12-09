/** The program's errors and the reader crate's, by code. */
import { KIT_ERRORS, programError, type ErrorTable, type ProgramError } from "rollup-kit-web";

/** `depthmark::Error`, `0x7000..`. */
export const DEPTHMARK_ERRORS: ErrorTable = {
  0x7000: { name: "InvalidInstruction", message: "The program did not understand the request." },
  0x7001: { name: "Unauthorized", message: "This key does not hold the role that needs." },
  0x7002: { name: "Paused", message: "Paused by the operator." },
  0x7003: { name: "RuleTooLong", message: "The rule is longer than 510 bytes." },
  0x7004: { name: "BadParams", message: "A parameter is outside its bounds." },
  0x7005: { name: "WeightsSum", message: "The weights do not sum to exactly 100%." },
  0x7006: { name: "WeightAboveCap", message: "A weight is above the index's cap." },
  0x7007: { name: "TooFewConstituents", message: "An index needs at least 5 constituents." },
  0x7008: { name: "RebalanceTooSoon", message: "Less than 6 days since the last rebalance." },
  0x7009: { name: "EpochMismatch", message: "The weights and the level state are out of step." },
  0x700a: { name: "MintMismatch", message: "A board slot does not hold the expected token." },
  0x700b: { name: "StalePrice", message: "A price is missing or too old." },
  0x700c: { name: "PriceMoveTooLarge", message: "The price moved too far at once." },
  0x700d: { name: "ConfidenceTooWide", message: "The price is too uncertain." },
  0x700e: { name: "RollTooSoon", message: "Less than 24 hours since the base last moved." },
  0x700f: { name: "IndexNotActive", message: "The index is not active." },
  0x7010: { name: "NotRetired", message: "The index must be retired first." },
  0x7011: { name: "SlotInUse", message: "That board slot still holds a token an index uses." },
  0x7012: { name: "MissingPage", message: "A board page the index draws from was not passed." },
};

/** `depthmark_reader::Error`, `0x7D00..`: what a consumer program fails with. */
export const READ_ERRORS: ErrorTable = {
  0x7d00: { name: "NotALevelBoard", message: "Not a Depthmark level page." },
  0x7d01: { name: "WrongPage", message: "Not the page this index lives in." },
  0x7d02: { name: "UnknownIndex", message: "The index has no published level." },
  0x7d03: { name: "Halted", message: "The level is halted." },
  0x7d04: { name: "Stale", message: "The level is older than accepted." },
  0x7d05: { name: "ConfidenceTooWide", message: "The level is less certain than accepted." },
};

export const ALL_ERRORS: ErrorTable = { ...KIT_ERRORS, ...DEPTHMARK_ERRORS, ...READ_ERRORS };

/** The program error in a failed transaction or its logs, if it is one of ours. */
export const explain = (failure: unknown): ProgramError | null => programError(failure, ALL_ERRORS);
