export interface HealthCheckResponse {
  appVersion: string;
  os: string;
  arch: string;
  nativeBackendStatus: "ok" | "degraded";
}
