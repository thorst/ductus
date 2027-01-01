import { Link } from "@tanstack/react-router";
import type { Schemas } from "@/api/client";
import { Table, Td, Th } from "@/components/ui/table";
import { bytes, count, ms, timestamp } from "@/lib/format";

type Entry = Schemas["AuditEntry"];

/** The log's action names in plain words (the names themselves are in the API and the export). */
export const ACTIONS: Record<string, string> = {
  "session.sign_in": "Signed in",
  "session.failed": "Failed sign-in",
  "session.sign_out": "Signed out",
  "password.change": "Changed their password",
  "password.reset": "Reset a password",
  "second_factor.enrol": "Set up a second factor",
  "second_factor.remove": "Removed their second factor",
  "second_factor.recovery_codes": "Made new recovery codes",
  "license.install": "Installed a license file",
  "user.reset_second_factor": "Reset a second factor",
  "user.create": "Created a user",
  "user.update": "Changed a user",
  "user.disable": "Disabled a user",
  "user.unlock": "Unlocked a user",
  "user.sign_out": "Signed a user out everywhere",
  "user.directory_change": "Directory changed a user",
  "user.directory_refused": "Directory refused a user",
  "token.create": "Created a token",
  "token.revoke": "Revoked a token",
  "message.payload.read": "Viewed a payload",
  "message.search": "Searched messages",
  "message.resend": "Resent a quarantined message",
  "message.try": "Tried a message",
  "message.replay": "Replayed a message",
  "message.edit": "Edited and resent a message",
  "archive.replay": "Replayed archived messages",
  "message.dismiss": "Dismissed a quarantined message",
  "destination.pause": "Paused a destination",
  "destination.resume": "Resumed a destination",
  "destination.pause_key": "Paused a key",
  "destination.resume_key": "Resumed a key",
  "destination.resend": "Resent a period",
  "interface.link_pause": "Paused an interface's links",
  "interface.link_resume": "Resumed an interface's links",
  "interface.console": "Changed a console level",
  "interface.console_end": "Ended a console level",
  "engine.drain": "Started a drain",
  "engine.resume": "Resumed taking messages",
  "lookups.clear": "Emptied the lookup cache",
  "retention.change": "Retention or archive settings changed",
  "retention.purge": "Deleted what was past its retention",
  "archive.move": "Moved archived segments to the cold tier",
  "archive.lock": "Locked archived segments",
  "archive.object_delete": "Deleted purged objects from the cold tier",
  "retention.confirm": "Confirmed shorter retention or archive windows",
  "database.maintenance": "Maintained the database",
  "doctor.run": "Ran connection checks",
  "audit.export": "Exported the audit log",
  "engine.export": "Exported the engine's database",
  "engine.import": "Imported an engine's database",
  "alert.ack": "Acknowledged an alert",
  "alert.silence": "Silenced an alert",
  "alert.unsilence": "Ended an alert's silence",
  "alert.test": "Sent a test notification",
  "engine.start": "Engine started",
  "engine.stop": "Engine stopped",
  "engine.handover": "Engine handed over",
  "engine.reload": "Engine reloaded its project",
  "engine.refused": "Engine start refused",
  "interface.stopped": "Interface stopped",
  "interface.partitions_raised": "Interface lanes raised with messages waiting",
  "interface.lanes_changed": "Interface lanes changed",
  "interface.lanes_settled": "Interface's old lanes emptied",
  "release.store": "Stored a release",
  "release.check": "Checked a release",
  "release.deploy": "Deployed a release",
  "release.force": "Deployed over someone's work",
  "release.rollback": "Rolled back to a release",
  "release.schedule": "Scheduled a deploy",
  "release.unschedule": "Cancelled a scheduled deploy",
  "release.schedule_missed": "A scheduled deploy was missed",
  "release.download": "Downloaded a release",
  "release.pull": "Brought a release from another engine",
};

/** Why a start was refused, from its detail (`reason`: `owned` or `lanes`). */
function refusal(d: Record<string, unknown>): string {
  if (d.reason === "owned") {
    const owners = Array.isArray(d.owners) ? (d.owners as Record<string, unknown>[]) : [];
    const names = Array.isArray(d.interfaces) ? (d.interfaces as string[]) : [];
    const who = owners.map((o) => `${String(o.host)} (pid ${String(o.pid)})`).join(", ");
    return `another engine runs ${names.join(", ")}${who ? ` on ${who}` : ""}`;
  }
  if (d.reason === "lanes") {
    const stranded = Array.isArray(d.stranded) ? (d.stranded as Record<string, unknown>[]) : [];
    const where = stranded.map((s) => `${String(s.interface)} → ${String(s.destination)}: ${String(s.waiting)}`);
    return `messages waiting in lanes it no longer has (${where.join(", ")})`;
  }
  if (d.reason === "handover_lanes") {
    const lowered = Array.isArray(d.lowered) ? (d.lowered as Record<string, unknown>[]) : [];
    const which = lowered.map((l) => `${String(l.interface)}: ${String(l.before)} → ${String(l.now)}`);
    return `a handover can't lower lanes (${which.join(", ")}): restart instead`;
  }
  return "";
}

/** "v0.6.0 (pid 4120) → v0.6.1 (pid 5233) · sending paused 180 ms", from an `engine.handover` detail. */
function handover(d: Record<string, unknown>): string {
  const side = (v: unknown) => {
    const s = (v ?? {}) as Record<string, unknown>;
    return `v${String(s.version ?? "")} (pid ${String(s.pid ?? "")})`;
  };
  const paused = typeof d.sending_paused_ms === "number" ? ` · sending paused ${ms(d.sending_paused_ms)}` : "";
  return `${side(d.from)} → ${side(d.to)}${paused}`;
}

/**
 * "in place: adt-in, lab-out · asked by todd: new lab codes", "nothing to apply · asked by systemd
 * (systemctl reload)", "refused: <why>", from an `engine.reload` detail.
 */
function reload(d: Record<string, unknown>): string {
  const names = Array.isArray(d.interfaces) ? (d.interfaces as string[]) : [];
  const first =
    d.applied === "in_place"
      ? `in place: ${names.length > 0 ? names.join(", ") : "the environment's values"}`
      : d.applied === "nothing"
        ? "nothing to apply"
        : `refused: ${String(d.outcome ?? "").split("\n")[0]}`;
  const by = typeof d.by === "string" && d.by ? ` · asked by ${d.by}` : "";
  const why = typeof d.reason === "string" && d.reason ? `: ${d.reason}` : "";
  return `${first}${by}${why}`;
}

/** "2,500 messages", "1 segment"; nothing for none. */
function some(n: unknown, one: string, many = `${one}s`): string[] {
  return typeof n === "number" && n > 0 ? [`${count(n)} ${n === 1 ? one : many}`] : [];
}

/** What the engine deleted, moved or locked (1.3.9), from the row's detail. */
function lifecycle(d: Record<string, unknown>): string {
  const day = (v: unknown) => (typeof v === "string" ? v.slice(0, 10) : "");
  const parts = [
    ...some(d.messages, "message"),
    ...(typeof d.messages_estimate === "number" ? [`about ${count(d.messages_estimate)} messages`] : []),
    ...some(d.index_rows, "index row"),
    ...some(d.segments, "segment"),
    ...some(d.objects, "object"),
  ];
  if (typeof d.bytes === "number" && d.bytes > 0) parts.push(bytes(d.bytes));
  if (d.from) parts.push(`${day(d.from)} to ${day(d.to)}`);
  else if (d.oldest) parts.push(`received ${day(d.oldest)} to ${day(d.newest)}`);
  if (Array.isArray(d.interfaces)) parts.push((d.interfaces as string[]).join(", "));
  if (Array.isArray(d.archived) && d.archived.length > 0)
    parts.push(`archived: ${(d.archived as string[]).join(", ")}`);
  if (typeof d.locked_until === "string") {
    parts.push(
      `${typeof d.locked === "number" ? `${count(d.locked)} locked, the last` : "locked"} until ${day(d.locked_until)}`,
    );
  }
  if (typeof d.why === "string") parts.push(d.why);
  return parts.join(" · ");
}

/** `retention.change`'s settings (1.3.9), from and to; "" for a retention in days (its own words). */
function kept(d: Record<string, unknown>): string {
  const side = (key: string, name: string, word: (v: unknown) => string) => {
    const change = d[key] as Record<string, unknown> | undefined;
    return change
      ? `${name}: ${word(change.from)} → ${word(change.to)}${change.waiting === true ? " (waits for a confirmation)" : ""}`
      : "";
  };
  const cold = (v: unknown) => {
    if (!v) return "none";
    const c = v as Record<string, unknown>;
    return `${String(c.store)} after ${String(c.after)}${c.lock ? `, locked for ${String(c.lock)}` : ""}`;
  };
  return (
    side("archive", "archive windows", String) ||
    side("archiving", "archive", (v) => (v ? "on" : "off")) ||
    side("cold", "cold tier", cold) ||
    side("quarantined", "quarantined messages", String) ||
    (d.to !== undefined ? `${String(d.from ?? "?")} → ${String(d.to)} days` : "")
  );
}

const VIA: Record<string, string> = { session: "web UI", token: "API token", cli: "command line", engine: "engine" };

/** The most useful line about an entry: the reason if there is one, else what the detail says. */
export function summary(e: Entry): string {
  const d = (e.detail ?? {}) as Record<string, unknown>;
  if (e.action === "engine.refused") return refusal(d);
  if (e.action === "engine.handover") return handover(d);
  if (e.action === "engine.reload") return reload(d);
  if (["retention.purge", "archive.move", "archive.lock", "archive.object_delete"].includes(e.action)) {
    return lifecycle(d);
  }
  if (e.action === "retention.change") return kept(d);
  if (e.action === "interface.partitions_raised") {
    return `${String(d.before)} → ${String(d.now)} lanes with ${String(d.waiting)} waiting`;
  }
  if (e.action === "interface.lanes_changed") {
    const before = d.before === null || d.before === undefined ? "?" : String(d.before);
    const key = d.key_changed === true ? " (new key)" : "";
    const adopted = d.adopted === true ? " · an older version ran it since" : "";
    return `${before} → ${String(d.now)} lanes${key}; ${String(d.waiting ?? 0)} waiting go first${adopted}`;
  }
  if (e.action === "interface.lanes_settled" && typeof d.seconds === "number") {
    return `nothing waits in the old lanes: ${String(d.lanes)} lanes, settled after ${ms(d.seconds * 1000)}`;
  }
  const parts: string[] = [];
  if (typeof d.reason === "string" && d.reason) parts.push(d.reason);
  if (Array.isArray(d.messages) && d.messages.length > 1) parts.push(`${d.messages.length} messages`);
  if (typeof d.deliveries === "number" && d.deliveries > 1) parts.push(`${d.deliveries} deliveries`);
  if (Array.isArray(d.destinations) && d.destinations.length > 0) parts.push((d.destinations as string[]).join(", "));
  if (typeof d.copy === "number") parts.push(`copy ${d.copy}`);
  if (e.action === "engine.start") {
    parts.push(`v${String(d.version ?? "")}`);
    if (d.previous === "unclean") parts.push("the previous run did not stop cleanly");
  }
  if (e.action === "engine.stop") parts.push(d.forced ? "forced" : "clean");
  if (e.action === "alert.silence" && typeof d.until === "string") parts.push(`until ${timestamp(d.until)}`);
  if (e.action === "alert.ack" && typeof d.state === "string") parts.push(d.state);
  if (e.action === "interface.stopped" && typeof d.reason === "string") parts.push(d.reason);
  if (e.action === "session.failed") {
    if (typeof d.reason === "string") parts.push(d.reason);
    if (d.locked === true) parts.push("the account is now locked");
  }
  return [...new Set(parts)].join(" · ");
}

/**
 * Audit entries as a table: when, who and how, what, what it concerned, and the reason or details.
 * `whose` hides the who/how columns on a person's own activity.
 */
export function AuditTable({ entries, whose = true, label }: { entries: Entry[]; whose?: boolean; label: string }) {
  return (
    <Table aria-label={label}>
      <thead>
        <tr>
          <Th>When</Th>
          {whose && <Th>Who</Th>}
          {whose && <Th>How</Th>}
          <Th>What</Th>
          <Th>About</Th>
          <Th>Details</Th>
        </tr>
      </thead>
      <tbody>
        {entries.map((e) => (
          <tr key={e.id} className="hover:bg-hover">
            <Td className="tabular-nums">{timestamp(e.at)}</Td>
            {whose && (
              <Td>
                {e.actor}
                {e.actor_kind === "token" && <span className="text-xs text-muted"> (token)</span>}
              </Td>
            )}
            {whose && (
              <Td className="text-xs">
                {VIA[e.via ?? ""] ?? e.via ?? ""}
                {e.ip && <span className="block font-mono text-muted">{e.ip}</span>}
              </Td>
            )}
            <Td>
              {ACTIONS[e.action] ?? e.action}
              {e.outcome !== "ok" && <span className="ml-1 font-medium text-bad">({e.outcome})</span>}
            </Td>
            <Td className="text-xs break-words">
              {e.subject}
              {e.interface && e.interface !== e.subject && (
                <span className="block">
                  <Link to="/interfaces/$name" params={{ name: e.interface }}>
                    {e.interface}
                  </Link>
                </span>
              )}
              {e.message != null && (
                <Link to="/messages/$id" params={{ id: e.message }} className="block font-mono">
                  message {e.message}
                </Link>
              )}
            </Td>
            <Td className="max-w-md text-xs break-words">{summary(e)}</Td>
          </tr>
        ))}
      </tbody>
    </Table>
  );
}
