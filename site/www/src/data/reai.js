// ReAI's public price list, for the comparison on /priser/. A comparison must be true on the day
// it is read, so it carries the date it was checked and takes itself down when that is too old.
// To renew: re-read `source`, correct `tiers` and the text under the table in priser.astro, and move `checked`.
export const REAI = {
  source: "https://reai.no/pris/",
  checked: "2026-12-26",
  // [vouchers a year up to, kroner a year ex. VAT]
  tiers: [[15, 500], [100, 1500], [300, 3000], [500, 4500], [1000, 10000], [5000, 18000]],
};
const MAX_AGE_DAYS = 90;
export const reaiIsFresh = (now = Date.now()) => now - Date.parse(REAI.checked) < MAX_AGE_DAYS * 86_400_000;

// One row per ReAI tier, against the smallest regnmed plan in force that covers it.
export function compareWithReai(plans) {
  const sized = plans
    .filter((p) => p.price_ore_per_month != null && p.voucher_limit)
    .sort((a, b) => a.voucher_limit - b.voucher_limit);
  return REAI.tiers.flatMap(([vouchers, kr]) => {
    const plan = sized.find((p) => p.voucher_limit >= vouchers);
    return plan ? [{ vouchers, plan: plan.name, oursOre: plan.price_ore_per_month * 12, theirsOre: kr * 100 }] : [];
  });
}
