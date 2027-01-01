// What operators do: resend and correct messages (one by one, or a period to one destination),
// pause and resume destinations (or one key of one). Each call
// returns the engine's answer (or throws its refusal as an `ApiError`); `useRefresh` then
// fetches again what it changed, so every screen shows it at once.

import { useQuery, useQueryClient } from "@tanstack/react-query";
import { api, ApiError, unwrap, type Schemas } from "./client";
import { session } from "./queries";

/** Operators and admins act; viewers look (the engine enforces it, this just hides the buttons). */
export function useCanOperate(): boolean {
  const { data } = useQuery(session);
  return data?.role === "operator" || data?.role === "admin";
}

/** Admins manage users and tokens. */
export function useIsAdmin(): boolean {
  const { data } = useQuery(session);
  return data?.role === "admin";
}

/** Can the signed-in caller read message payloads (patient data)? Admins can; others need the permission. */
export function useCanReadPayloads(): boolean {
  const { data } = useQuery(session);
  return data?.role === "admin" || !!data?.permissions.includes("payloads");
}

/** Can the signed-in caller read the audit log? Admins can; others need the permission. */
export function useCanAudit(): boolean {
  const { data } = useQuery(session);
  return data?.role === "admin" || !!data?.permissions.includes("audit");
}

/** Can the signed-in caller store, check and deploy releases? Operators and admins with the permission. */
export function useCanDeploy(): boolean {
  const { data } = useQuery(session);
  return data?.role === "admin" || (data?.role === "operator" && data.permissions.includes("deploy"));
}

/** Fetch again everything an action can change. */
export function useRefresh() {
  const queryClient = useQueryClient();
  return () =>
    Promise.all(
      [
        "message",
        "messages",
        "quarantine",
        "interfaces",
        "hotspots",
        "retention",
        "drain",
        "engine",
        "tokens",
        "users",
        "me",
        "audit",
        "alerts",
        "certificates",
        "doctor",
        "releases",
        "deployments",
        "upstream",
      ].map((key) => queryClient.invalidateQueries({ queryKey: [key] })),
    );
}

const reason = (text: string) => (text ? text : undefined);

/** Send a message again: to `destinations`, whatever their delivery ended as. */
export async function resend(id: number, destinations: string[], why: string) {
  return unwrap(
    await api.POST("/messages/{id}/resend", {
      params: { path: { id } },
      body: { destinations, reason: reason(why) },
    }),
  );
}

/** One quarantined delivery picked on the quarantine screen. */
export interface Picked {
  id: number;
  destination: string;
}

/**
 * Resend quarantined deliveries, grouped by destination name (at most 500 messages a call). Only
 * deliveries still quarantined go: one someone resolved meanwhile is skipped, never replayed.
 */
export async function resendQuarantined(picked: Picked[], why: string) {
  const byDestination = new Map<string, Picked[]>();
  for (const p of picked) byDestination.set(p.destination, [...(byDestination.get(p.destination) ?? []), p]);
  const result: Schemas["BulkResendResult"] = { resent: [], skipped: [] };
  for (const [destination, items] of byDestination) {
    const ids = items.map((p) => p.id);
    for (let i = 0; i < ids.length; i += 500) {
      const answer = unwrap(
        await api.POST("/messages/resend", {
          body: { ids: ids.slice(i, i + 500), destination, quarantined_only: true, reason: reason(why) },
        }),
      );
      result.resent.push(...answer.resent);
      result.skipped.push(...answer.skipped);
    }
  }
  return result;
}

/**
 * Dismiss quarantined deliveries (nobody will fix or resend them): they become filtered, with who
 * and why, and leave the quarantine. Grouped by destination name like `resendQuarantined`; the
 * reason is required and goes in the audit log.
 */
export async function dismissQuarantined(picked: Picked[], why: string) {
  const byDestination = new Map<string, Picked[]>();
  for (const p of picked) byDestination.set(p.destination, [...(byDestination.get(p.destination) ?? []), p]);
  const result: Schemas["DismissResult"] = { dismissed: [], skipped: [] };
  for (const [destination, items] of byDestination) {
    const ids = items.map((p) => p.id);
    for (let i = 0; i < ids.length; i += 500) {
      const answer = unwrap(
        await api.POST("/messages/dismiss", { body: { ids: ids.slice(i, i + 500), destination, reason: why } }),
      );
      result.dismissed.push(...answer.dismissed);
      result.skipped.push(...answer.skipped);
    }
  }
  return result;
}

/** Dismiss one message's quarantined delivery to `destination`. */
export async function dismissDelivery(id: number, destination: string, why: string) {
  return unwrap(
    await api.POST("/messages/{id}/dismiss", {
      params: { path: { id } },
      body: { destinations: [destination], reason: why },
    }),
  );
}

/** Queue a corrected copy of a message for `destinations`. */
export async function editAndResend(id: number, payload: string, destinations: string[], why: string) {
  return unwrap(
    await api.POST("/messages/{id}/edit", {
      params: { path: { id } },
      body: { payload, destinations, reason: reason(why) },
    }),
  );
}

export async function pause(name: string, destination: string, why: string) {
  return unwrap(
    await api.POST("/interfaces/{name}/destinations/{destination}/pause", {
      params: { path: { name, destination } },
      body: { reason: reason(why) },
    }),
  );
}

export async function resume(name: string, destination: string) {
  return unwrap(
    await api.DELETE("/interfaces/{name}/destinations/{destination}/pause", {
      params: { path: { name, destination } },
    }),
  );
}

/**
 * Hold one ordering key's messages for a destination (or quarantine them), until `until` (an ISO
 * time; none: until resumed). Needs `payloads`.
 */
export async function pauseKey(
  name: string,
  destination: string,
  key: string,
  why: string,
  quarantine: boolean,
  until: string | null,
) {
  return unwrap(
    await api.POST("/interfaces/{name}/destinations/{destination}/keys/pause", {
      params: { path: { name, destination } },
      body: { key, reason: reason(why), quarantine, until },
    }),
  );
}

/**
 * A period's messages again to one destination: `quarantined`, `missing` (also filtered, and
 * those from before the destination was added) or `all`. `dryRun` counts what would go and changes
 * nothing (the Preview). A key needs `payloads`.
 */
export async function resendPeriod(
  name: string,
  destination: string,
  request: {
    since: string;
    which: Schemas["ResendWhich"];
    key: string | null;
    dryRun: boolean;
    why: string;
  },
) {
  return unwrap(
    await api.POST("/interfaces/{name}/destinations/{destination}/resend", {
      params: { path: { name, destination } },
      body: {
        since: request.since,
        which: request.which,
        key: request.key,
        dry_run: request.dryRun,
        reason: reason(request.why),
      },
    }),
  );
}

/** What the key's pause held is sent first, in order. */
export async function resumeKey(name: string, destination: string, key: string) {
  return unwrap(
    await api.DELETE("/interfaces/{name}/destinations/{destination}/keys/pause", {
      params: { path: { name, destination }, query: { key } },
    }),
  );
}

/**
 * Ask a `source: link` interface's sending engines to hold their messages, until `until` (an
 * ISO time; none: until resumed).
 */
export async function pauseLink(name: string, why: string, until: string | null) {
  return unwrap(
    await api.POST("/interfaces/{name}/link/pause", {
      params: { path: { name } },
      body: { reason: reason(why), until },
    }),
  );
}

/** Give an interface a `console` level of its own for `minutes`. */
export async function setConsole(name: string, level: string, minutes: number, why: string) {
  return unwrap(
    await api.POST("/interfaces/{name}/console", {
      params: { path: { name } },
      body: { level, minutes, reason: reason(why) },
    }),
  );
}

/** The environment's `console:` applies to the interface again. */
export async function endConsole(name: string) {
  return unwrap(await api.DELETE("/interfaces/{name}/console", { params: { path: { name } } }));
}

/** Its sending engines send again (their backlog first, in order). */
export async function resumeLink(name: string) {
  return unwrap(await api.DELETE("/interfaces/{name}/link/pause", { params: { path: { name } } }));
}

/**
 * What moving ownership would change (writes nothing). With no `interfaces` and no `resources`,
 * everything of `from`'s moves; naming any moves only those.
 */
export async function previewReassign(from: string, to: string, interfaces: string[], resources: string[]) {
  return unwrap(await api.POST("/owners/reassign/preview", { body: { from, to, interfaces, resources } }));
}

/** Install a license file (its whole text); refused, saying why, when this build doesn't take it. */
export async function installLicense(file: string) {
  return unwrap(await api.PUT("/license", { body: { file } }));
}

/** Confirm a shorter retention: deletes the interface's messages past it. */
export async function confirmRetention(name: string) {
  return unwrap(await api.POST("/retention/{name}/confirm", { params: { path: { name } } }));
}

/** Stop taking messages and deliver what's stored; with `stop`, the engine exits once drained. */
export async function startDrain(stop: boolean) {
  return unwrap(await api.POST("/drain", { body: { stop } }));
}

/** Forget the answers interface code's lookups keep (`cache`): each is asked for again. */
export async function clearLookups() {
  return unwrap(await api.POST("/lookups/clear"));
}

/** Take messages again. */
export async function endDrain() {
  return unwrap(await api.DELETE("/drain"));
}

/**
 * Check every connection (or only what `interfaces` use) from the engine's server: everything, logins
 * included, or only the certificates (DNS, TCP, the TLS handshake). The engine keeps the run.
 */
export async function runDoctor(interfaces: string[], timeoutMs: number, mode: "full" | "certificates" = "full") {
  return unwrap(await api.POST("/doctor", { body: { interfaces, timeout_ms: timeoutMs, mode } }));
}

export async function createToken(name: string, role: string, permissions: string[]) {
  return unwrap(await api.POST("/tokens", { body: { name, role, permissions } }));
}

export async function createUser(user: Schemas["NewUserRequest"]) {
  return unwrap(await api.POST("/users", { body: user }));
}

export async function updateUser(id: number, change: Schemas["UserUpdate"]) {
  return unwrap(await api.PATCH("/users/{id}", { params: { path: { id } }, body: change }));
}

export async function resetPassword(id: number, password: string) {
  const { response, error } = await api.POST("/users/{id}/password", {
    params: { path: { id } },
    body: { password },
  });
  if (!response.ok) unwrap({ response, error });
}

export async function unlockUser(id: number) {
  const { response, error } = await api.POST("/users/{id}/unlock", { params: { path: { id } } });
  if (!response.ok) unwrap({ response, error });
}

/** Ends every session of a person's (admin); how many ended. */
export async function endUserSessions(id: number) {
  return unwrap(await api.DELETE("/users/{id}/sessions", { params: { path: { id } } }));
}

/** Removes a person's second factor (admin): their next sign-in asks for the password only. */
export async function resetSecondFactor(id: number) {
  const { response, error } = await api.DELETE("/users/{id}/second-factor", { params: { path: { id } } });
  if (!response.ok) unwrap({ response, error });
}

/** A new key for your authenticator app (the QR code and the key as text), until a code confirms it. */
export async function startSecondFactor(password: string) {
  return unwrap(await api.POST("/me/second-factor", { body: { password } }));
}

/** Confirms the key shown with a code from the app; the answer holds the recovery codes, shown once. */
export async function confirmSecondFactor(code: string) {
  return unwrap(await api.POST("/me/second-factor/confirm", { body: { code } }));
}

/** New recovery codes in place of yours (shown once). */
export async function newRecoveryCodes(password: string) {
  return unwrap(await api.POST("/me/second-factor/recovery-codes", { body: { password } }));
}

/** Removes your own second factor (where it isn't required). */
export async function removeSecondFactor(password: string) {
  const { response, error } = await api.DELETE("/me/second-factor", { body: { password } });
  if (!response.ok) unwrap({ response, error });
}

export async function changePassword(current: string, next: string) {
  const { response, error } = await api.POST("/me/password", { body: { current, new: next } });
  if (!response.ok) unwrap({ response, error });
}

export async function updateProfile(change: Schemas["ProfileUpdate"]) {
  return unwrap(await api.PATCH("/me", { body: change }));
}

export async function endOtherSessions() {
  const { response, error } = await api.DELETE("/me/sessions");
  if (!response.ok) unwrap({ response, error });
}

export async function endSession(id: number) {
  const { response, error } = await api.DELETE("/me/sessions/{id}", { params: { path: { id } } });
  if (!response.ok) unwrap({ response, error });
}

export async function makeMyToken(name: string, role: string, permissions: string[]) {
  return unwrap(await api.POST("/me/tokens", { body: { name, role, permissions } }));
}

export async function revokeMyToken(name: string) {
  const { response, error } = await api.DELETE("/me/tokens/{name}", { params: { path: { name } } });
  if (!response.ok) unwrap({ response, error });
}

export async function revokeToken(name: string) {
  const { response, error } = await api.DELETE("/tokens/{name}", { params: { path: { name } } });
  if (!response.ok) unwrap({ response, error });
}

/** Someone is on it: no reminders until it gets worse or recovers. */
export async function acknowledgeAlert(id: number) {
  return unwrap(await api.POST("/alerts/{id}/ack", { params: { path: { id } } }));
}

/** Send nothing about an alert for `duration` (`4h`): planned work, a known outage. */
export async function silenceAlert(id: number, duration: string, why: string) {
  return unwrap(
    await api.POST("/alerts/{id}/silence", { params: { path: { id } }, body: { for: duration, reason: reason(why) } }),
  );
}

export async function unsilenceAlert(id: number) {
  return unwrap(await api.DELETE("/alerts/{id}/silence", { params: { path: { id } } }));
}

/** A test notification to a channel, now. */
export async function testChannel(name: string) {
  return unwrap(await api.POST("/alerts/channels/{name}/test", { params: { path: { name } } }));
}

/** Store a release file (`ductus release` wrote it) on this engine, as it is. */
export async function uploadRelease(file: Blob): Promise<Schemas["Stored"]> {
  // The body is the file's bytes, not JSON: sent with fetch, signed in and marked as the UI's.
  const response = await fetch("/api/v1/releases", {
    method: "POST",
    credentials: "same-origin",
    headers: { "Content-Type": "application/gzip", "X-Ductus": "1" },
    body: file,
  });
  const body: unknown = await response.json().catch(() => undefined);
  if (response.ok) return body as Schemas["Stored"];
  const error = body as { error?: string } | undefined;
  throw new ApiError(response.status, error?.error ?? `${response.status} ${response.statusText}`);
}

/** Run the gate on a stored release against this engine's environment (seconds); `ok` says whether it passed. */
export async function checkRelease(id: string) {
  return unwrap(await api.POST("/releases/{id}/check", { params: { path: { id } } }));
}

/** Bring a release here from the engine this one pulls from (stored, not deployed). */
export async function pullRelease(id: string) {
  return unwrap(await api.POST("/upstream/releases/{id}", { params: { path: { id } } }));
}

/** Schedule a deploy (`at`): the gate runs now; a failed gate, no reason, no permission are thrown. */
export async function scheduleDeploy(request: Schemas["DeployRequest"]): Promise<Schemas["ScheduleReport"]> {
  const { data, error, response } = await api.POST("/deployments", { body: request });
  if (response.status === 201 && data) return data as unknown as Schemas["ScheduleReport"];
  return unwrap<Schemas["ScheduleReport"]>({ data: undefined, error: error ?? data, response });
}

/** One message through an interface's code as the engine runs it, sending nothing (1.1.5). */
export async function tryMessage(name: string, request: Schemas["TryRequest"]): Promise<Schemas["TryAnswer"]> {
  return unwrap(await api.POST("/interfaces/{name}/try", { params: { path: { name } }, body: request }));
}

/** A fixture's text. */
export async function readFixture(name: string, file: string): Promise<string> {
  return unwrap(await api.GET("/interfaces/{name}/fixtures/{file}", { params: { path: { name, file } } })).text;
}

/** An HTTP interface's OpenAPI document, as the engine runs it: for the partners who call it. */
export async function interfaceOpenApi(name: string): Promise<unknown> {
  return unwrap(await api.GET("/interfaces/{name}/openapi", { params: { path: { name } } }));
}

/** Cancel a scheduled deploy that still waits. */
export async function cancelScheduled(id: number): Promise<Schemas["ScheduledInfo"]> {
  return unwrap(await api.DELETE("/deployments/scheduled/{id}", { params: { path: { id } } }));
}

/**
 * Deploy (or roll back): the engine answers with its report whether it deployed, refused before
 * anything ran (409), found problems in the gate (422) or couldn't take over (500). Only other
 * failures (no reason, no permission, no such release) are thrown.
 */
export async function deployRelease(request: Schemas["DeployRequest"]): Promise<Schemas["DeployReport"]> {
  const { data, error, response } = await api.POST("/deployments", { body: request });
  // Without `at` the engine never answers 201 (scheduled).
  if (data && !("scheduled" in data)) return data;
  if (error && typeof error === "object" && "outcome" in error) return error as Schemas["DeployReport"];
  return unwrap<Schemas["DeployReport"]>({ data: undefined, error, response });
}
