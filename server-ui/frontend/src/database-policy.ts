export type Table = {
  name: string;
  columns: { name: string; type: string; redacted: boolean }[];
  actions: string[];
};
export type Row = { values: Record<string, string | null>; version: string; revocable?: boolean };

const credential = {keys:["management_id", "account", "scope"], actions:["revoke"]};
const policies = new Map([
  ["pool_members", {keys:["account", "pool"], actions:["add","delete"]}],
  ["admission_limits", {keys:["tenant", "outstanding_tasks", "schedules"], actions:["add","delete"]}],
  ["tokens", credential],
  ["console_sessions", credential],
]);

export function allow(table: Table, action: "add" | "delete" | "revoke") {
  const policy = policies.get(table.name);
  if (!policy?.actions.includes(action) || !table.actions.includes(action)) return false;
  return policy.keys.every(key =>
    table.columns.some(c => c.name === key && c.redacted === false));
}

export function rowAction(table: Table, row: Row) {
  if (typeof row.version !== "string" || !row.version) return;
  if (allow(table,"delete")) return "delete";
  const {scope} = row.values;
  const customer = scope === "consumer" || (table.name === "tokens" && scope === "consumer_read");
  return row.revocable === true && customer && allow(table,"revoke") &&
    credential.keys.every(key => typeof row.values[key] === "string" && row.values[key])
    ? "revoke" : undefined;
}

export function change(table: Table, data: FormData, row: Row | null) {
  const keys = policies.get(table.name)?.keys;
  const action = row ? rowAction(table,row) : "add";
  const reason = String(data.get("reason") ?? "").trim();
  if (!keys || !action || (!row && !allow(table,action))) {
    throw Error("Refresh the table before continuing.");
  }
  if ([...reason].length < 8 || [...reason].length > 240 || /\p{Cc}/u.test(reason)) {
    throw Error("Enter 8 to 240 characters on one line.");
  }
  const values: Record<string, string> = {};
  for (const name of keys) {
    const value = row ? row.values[name] : data.get(name);
    if (typeof value !== "string" || !value.trim()) throw Error("Check all fields.");
    values[name] = row ? value : value.trim();
    if (!row && (name === "account" || name === "tenant")) values[name] = value.trim().toLowerCase();
  }
  return {action, values, reason, ...(row && {version:row.version})};
}
