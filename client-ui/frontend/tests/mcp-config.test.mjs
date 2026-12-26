import assert from "node:assert/strict";
import test from "node:test";
import { configuration } from "../src/mcp-config.ts";

for (const [installation, command, launcher] of [
  ["windows", "py", ["-3", "C:/Users/you/CoreKarma/desktop-mcp.py"]],
  ["docker", "python3", ["/absolute/path/to/desktop-mcp.py"]],
  ["native", "/absolute/path/to/compute-cli", ["mcp"]],
]) {
  test(`${installation} keeps monitoring and submission scopes separate in both formats`, () => {
    for (const access of ["inspect", "jobs"]) {
      const role = access === "jobs" ? "jobs" : "monitor";
      const server = "compute-pool-" + role;
      const config = JSON.parse(configuration(installation, "json", access)).mcpServers[server];
      assert.equal(config.command, command);
      const extra = installation === "native"
        ? (role === "monitor" ? ["--read-only"] : [])
        : (role === "jobs" ? ["--jobs"] : []);
      assert.deepEqual(config.args, [...launcher, ...extra]);
      const base = installation === "windows" ? "C:/Users/you/" : "/absolute/path/to/";
      assert.equal(config.env.POOL_TOKEN_FILE, base + role + ".token");
      assert.equal(config.env.POOL_CA, base + "ca.pem");
      const toml = configuration(installation, "codex", access);
      assert.ok(toml.includes(`[mcp_servers.${server}]`));
      for (const [key, value] of Object.entries({command, args: config.args, ...config.env})) {
        assert.ok(toml.split("\n").includes(`${key} = ${JSON.stringify(value)}`));
      }
      assert.doesNotMatch(toml, /[a-f0-9]{64}|--save-token/);
    }
  });
}
