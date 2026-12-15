import { bucket, defineRailway, github, postgres, preserve, project, service, volume } from "railway/iac";

export default defineRailway(() => {
  const Postgres = postgres("Postgres", { region: "asia-southeast1-eqsg3a" });
  Postgres.deploy = { multiRegionConfig: { "asia-southeast1-eqsg3a": { numReplicas: 1 } } };
  Postgres.networking = { privateNetworkEndpoint: "postgres" };
  const postgresVolume = volume("postgres-volume", { alerts: { usage: { "100": {}, "80": {}, "95": {} } }, allowOnlineResize: true, region: "asia-southeast1-eqsg3a", sizeMB: 5000 });
  const uwuwuServerVolume = volume("uwuwu-server-volume", { alerts: { usage: { "100": {}, "80": {}, "95": {} } }, allowOnlineResize: true, region: "asia-southeast1-eqsg3a", sizeMB: 5000 });
  const uwuwuServerData = bucket("uwuwu-server-data", { region: "sin" });
  const wikiBackup = service("wiki-backup", {
    source: github("yurvon-screamo/uwuwu-agent", { branch: "work/task-2276", checkSuites: false }),
    build: { buildEnvironment: "V3", builder: "DOCKERFILE", dockerfilePath: "server/ops/wiki-backup/Dockerfile", watchPatterns: ["server/ops/wiki-backup/*"] },
    replicas: { "asia-southeast1-eqsg3a": 1 },
    deploy: { cronSchedule: "15 3 * * *", restartPolicyType: "NEVER" },
    env: { DATABASE_URL: preserve(), UWUWU_S3_ACCESS_KEY: preserve(), UWUWU_S3_BUCKET: preserve(), UWUWU_S3_ENDPOINT: preserve(), UWUWU_S3_REGION: preserve(), UWUWU_S3_SECRET: preserve() },
  });
  const relay = service("relay", {
    build: { buildEnvironment: "V3", builder: "RAILPACK" },
    replicas: { "asia-southeast1-eqsg3a": 1 },
    networking: { tcpProxies: { "2333": {} } },
    env: { PORT: preserve(), RATHOLE_TOKEN: preserve() },
  });
  const uwuwuServer = service("uwuwu-server", {
    source: github("yurvon-screamo/uwuwu-agent", { branch: "master", checkSuites: false, rootDirectory: "server" }),
    build: { buildEnvironment: "V3", builder: "RAILPACK", watchPatterns: ["server/**"] },
    healthcheck: "/health",
    healthcheckTimeout: 180,
    replicas: { "asia-southeast1-eqsg3a": 1 },
    deploy: { limitOverride: { containers: { memoryBytes: 1000000000 } } },
    domains: ["agent.uwuwu.net", "mcp.agent.uwuwu.net"],
    cdn: { enabled: true, purgeOnDeploy: "all" },
    volumeMounts: { "/data": uwuwuServerVolume },
    env: { DATABASE_URL: preserve(), GEMINI_API_KEY: preserve(), GH_TOKEN: preserve(), GITEA_TOKENS: preserve(), MALLOC_ARENA_MAX: preserve(), MALLOC_MMAP_THRESHOLD_: preserve(), OPENROUTER_API_KEY: preserve(), RUST_LOG: preserve(), UWUWU_BOT_TOKEN_HELPER: preserve(), UWUWU_BOT_TOKEN_ORIGA_MARKETING: preserve(), UWUWU_EMBED_URL: preserve(), UWUWU_EXECUTOR_URL: preserve(), UWUWU_OAUTH_LOGIN_PASSWORD: preserve(), UWUWU_OPENCODE_GATE: preserve(), UWUWU_OPENCODE_PASSWORD: preserve(), UWUWU_S3_ACCESS_KEY: preserve(), UWUWU_S3_BUCKET: preserve(), UWUWU_S3_ENDPOINT: preserve(), UWUWU_S3_REGION: preserve(), UWUWU_S3_SECRET: preserve(), UWUWU_SERVER_BEARER: preserve(), UWUWU_SERVER_MODE: preserve(), UWUWU_SERVER_STATE: preserve(), UWUWU_SPAWNS_MAX_PER_HOUR: preserve(), UWUWU_WIKI_BOOTSTRAP: preserve(), UWUWU_ZAI_API_KEY: preserve() },
  });

  return project("uwuwu", {
    variables: { managed: true },
    resources: [wikiBackup, relay, Postgres, uwuwuServer, postgresVolume, uwuwuServerVolume, uwuwuServerData],
  });
});
