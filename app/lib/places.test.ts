/**
 * What /create says about the service's places for visitors' indices
 * before a wallet is asked to sign, from `GET /api/relay`.
 */
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { PlacesLine, placesLine, sponsorRefusal, type Sponsor } from "../components/publish-panel";

const NOON = Date.UTC(2026, 11, 14, 12) / 1000;
const open: Sponsor = { lamports: 99_970_000, remainingToday: 5, perWallet: 2, perPublishLamports: 4_356_600 };

describe("visitor places", () => {
  it("says how many places are free and how long an index is served", () => {
    expect(placesLine({ ...open, visitorPlaces: 2, visitorPlacesFree: 2, visitorTtlS: 172_800 }, NOON)).toEqual({ full: false, text: "2 of 2 visitor places are free. A published index is served for 48 hours, then suspended." });
    expect(placesLine({ ...open, visitorPlaces: 2, visitorPlacesFree: 1, visitorTtlS: 5_400 }, NOON)?.text).toBe("1 of 2 visitor places is free. A published index is served for 90 minutes, then suspended.");
    // A service that does not say how long: the count alone, and no duration is made up.
    expect(placesLine({ ...open, visitorPlaces: 1, visitorPlacesFree: 1, visitorTtlS: null }, NOON)?.text).toBe("1 of 1 visitor place is free.");
    expect(sponsorRefusal({ ...open, visitorPlaces: 2, visitorPlacesFree: 1 }, NOON)).toBeNull();
  });

  it("refuses before the wallet is asked when no place is free, with the time one comes back", () => {
    const full = { ...open, visitorPlaces: 2, visitorPlacesFree: 0, visitorTtlS: 172_800 };
    const today = "Both visitor places are taken until 18:30:00 UTC. You can still preview a rule.";
    expect(placesLine({ ...full, visitorPlaceFreeAt: NOON + 23_400 }, NOON)).toEqual({ full: true, text: today });
    // This is what disables Publish and hides the wallet list on /create.
    expect(sponsorRefusal({ ...full, visitorPlaceFreeAt: NOON + 23_400 }, NOON)).toBe(today);
    expect(sponsorRefusal({ ...full, visitorPlaceFreeAt: NOON + 86_400 + 660 }, NOON)).toBe("Both visitor places are taken until 15 Dec 2026 12:11:00 UTC. You can still preview a rule.");
    // No time reported, or one already past (an admission holds the place): no time is printed.
    for (const freeAt of [null, undefined, NOON - 5]) expect(sponsorRefusal({ ...full, visitorPlaceFreeAt: freeAt }, NOON)).toBe("Both visitor places are taken right now. You can still preview a rule.");
    expect(sponsorRefusal({ ...full, visitorPlaces: 1 }, NOON)).toBe("The one visitor place is taken right now. You can still preview a rule.");
    expect(sponsorRefusal({ ...full, visitorPlaces: 4 }, NOON)).toBe("All 4 visitor places are taken right now. You can still preview a rule.");
    // The sponsor's own refusals come first: they are about the wallet that pays.
    expect(sponsorRefusal({ ...full, remainingToday: 0 }, NOON)).toMatch(/No sponsored publishes are left today/);
  });

  it("says nothing when the relay did not report the places", () => {
    for (const silent of [null, open, { ...open, visitorPlaces: 2 }, { ...open, visitorPlacesFree: 0 }]) {
      expect(placesLine(silent, NOON)).toBeNull();
      expect(sponsorRefusal(silent, NOON)).toBeNull();
      expect(renderToStaticMarkup(createElement(PlacesLine, { sponsor: silent }))).toBe("");
    }
  });

  it("prints the sentence as a status line, in the error colour when full", () => {
    expect(renderToStaticMarkup(createElement(PlacesLine, { sponsor: { visitorPlaces: 2, visitorPlacesFree: 2 } }))).toBe('<p class="muted" role="status">2 of 2 visitor places are free.</p>');
    expect(renderToStaticMarkup(createElement(PlacesLine, { sponsor: { visitorPlaces: 2, visitorPlacesFree: 0 } }))).toBe('<p class="error" role="status">Both visitor places are taken right now. You can still preview a rule.</p>');
  });
});
