import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import vm from "node:vm";

const window = {};
vm.runInNewContext(readFileSync(new URL("../../shared/usage-history.js", import.meta.url), "utf8"), { window });
const { creditCarryFields } = window.poolUsageHistory;
const settled = { tariff: { asset: "contribution", meter: "cpu-v2" }, hold_state: "settled" };

test("shows exact carry fractions and preserves zero", () => {
  const values = creditCarryFields({ ...settled, cpu_carry_in: "0", cpu_carry_out: "500001" });
  assert.equal(values[0][1], "0 microcredits");
  assert.equal(values[1][1], "0.500001 microcredits");
  assert.equal(creditCarryFields({ ...settled, tariff: {asset:"contribution",meter:"cpu-v3"}, cpu_carry_out:"500001" })[1][1], "0.500001 microcredits");
  assert.equal(creditCarryFields({ ...settled, tariff: {asset:"contribution",meter:"gpu-result-v1"} }).length, 0);
});

test("missing carry stays unknown and unrelated tariffs have no carry fields", () => {
  assert.equal(creditCarryFields(settled)[0][1], "Unavailable");
  assert.equal(creditCarryFields({ ...settled, hold_state: "held" }).length, 0);
  assert.equal(creditCarryFields({ ...settled, tariff: { asset: "owner", meter: "cpu-v2" } }).length, 0);
  assert.equal(creditCarryFields({ ...settled, tariff: { asset: "contribution", meter: "cpu-v1" } }).length, 0);
});

test("registration credit is never added twice or inferred from historical grants", () => {
  const fields = (granted, registration) => Array.from(window.poolUsageHistory.creditGrantFields({
    granted_base_units:granted, registration_bonus_base_units:registration,
  }), row => Array.from(row));
  assert.deepEqual(fields("10000000", "10000000"), [["Registration bonus","10000000"]]);
  assert.deepEqual(fields("15000000", "0"), [["Registration bonus","0"], ["Earlier grants","15000000"]]);
  assert.deepEqual(fields("15000000", undefined), [["Grants","15000000"]]);
  assert.deepEqual(fields("0", "10000000"), [["Grants","0"]]);
  assert.deepEqual(fields("9007199254740993", "10000000"), [["Registration bonus","10000000"], ["Earlier grants","9007199244740993"]]);
});
