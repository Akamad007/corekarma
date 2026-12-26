export type Installation = "docker" | "windows" | "native";
export type Format = "codex" | "json";
export type Access = "inspect" | "jobs";

export function configuration(installation: Installation, format: Format, access: Access) {
  const docker = installation !== "native";
  const windows = installation === "windows";
  const home = windows ? "C:/Users/you" : "/absolute/path/to";
  const jobs = access === "jobs";
  const name = jobs ? "compute-pool-jobs" : "compute-pool-monitor";
  const command = windows ? "py" : docker ? "python3" : "/absolute/path/to/compute-cli";
  const args = docker
    ? [...(windows ? ["-3"] : []), windows ? `${home}/CoreKarma/desktop-mcp.py` : `${home}/desktop-mcp.py`, ...(jobs ? ["--jobs"] : [])]
    : ["mcp", ...(jobs ? [] : ["--read-only"])];
  const env: Record<string, string> = {
    POOL_URL: "https://192.168.50.10:9443",
    POOL_CA: `${home}/ca.pem`,
    POOL_TOKEN_FILE: `${home}/${jobs ? "jobs" : "monitor"}.token`,
  };
  if (!docker) {
    env.POOL_NETWORK_SCOPE = "private-lan";
    env.POOL_PUBLIC_PEERS = "deny";
    env.POOL_PEER_DIR = "/absolute/path/to/client-peer";
    env.POOL_ALLOWED_PRIVATE_PEERS = "192.168.50.20,192.168.50.30";
  }
  if (format === "json") return JSON.stringify({ mcpServers: { [name]: { command, args, env } } }, null, 2);
  return [
    `[mcp_servers.${name}]`, `command = ${JSON.stringify(command)}`,
    `args = ${JSON.stringify(args)}`, "", `[mcp_servers.${name}.env]`,
    ...Object.entries(env).map(([key, value]) => `${key} = ${JSON.stringify(value)}`),
  ].join("\n");
}
