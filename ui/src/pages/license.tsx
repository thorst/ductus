import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Upload } from "lucide-react";
import { useRef, useState } from "react";
import { installLicense, useIsAdmin } from "@/api/actions";
import { ApiError, type Schemas } from "@/api/client";
import { license } from "@/api/queries";
import { Field, Loaded, PageHeader } from "@/components/page";
import { Button } from "@/components/ui/button";
import { Card, CardHeader, CardTitle } from "@/components/ui/card";
import { cn } from "@/lib/utils";

/**
 * Which build runs, and the license file it reads. The community edition has no paid features
 * and takes no license; the official build runs as the community edition until a file is
 * installed. Nothing here stops messages: a lapsed license only locks changes to paid features'
 * settings, and every page says so in a banner while it's ending or has ended.
 */
export function LicensePage() {
  const query = useQuery(license);
  return (
    <>
      <PageHeader title="License">
        Which build runs, and what its license grants. Nothing here stops messages.
      </PageHeader>
      <Loaded query={query}>{(status) => <Status status={status} />}</Loaded>
    </>
  );
}

const STATE: Record<Schemas["LicenseState"], { label: string; tone: string }> = {
  none: { label: "None installed", tone: "text-muted" },
  valid: { label: "Valid", tone: "text-ok" },
  ending: { label: "Ending soon", tone: "text-warn" },
  lapsed: { label: "Lapsed", tone: "text-bad" },
  refused: { label: "Not accepted", tone: "text-bad" },
};

const day = (at: string) => at.slice(0, 10);

function Status({ status }: { status: Schemas["LicenseStatus"] }) {
  const isAdmin = useIsAdmin();
  if (!status.takes_licenses) {
    return (
      <Card className="max-w-2xl p-4" aria-label="This build">
        <p className="text-sm">
          This is the <strong>community edition</strong>: it has no paid features, so there&rsquo;s nothing to license.
          The official build (getductus.com) runs this same engine on this same database and takes license files.
        </p>
      </Card>
    );
  }
  const l = status.license;
  const state = STATE[status.state];
  return (
    <div className="flex max-w-2xl flex-col gap-6">
      <Card aria-label="License">
        <CardHeader>
          <CardTitle>
            {status.edition} edition · <span className={state.tone}>{state.label}</span>
          </CardTitle>
        </CardHeader>
        <div className="p-4 pt-0">
          {status.banner && (
            <p role="status" className="mb-4 text-sm">
              {status.banner}
            </p>
          )}
          {status.state === "none" && (
            <p className="text-sm text-muted">
              Paid features are off until a license file is installed. Everything else runs as in the community edition.
            </p>
          )}
          {status.refused && <p className="mb-4 text-sm text-bad">{status.refused}</p>}
          {l && (
            <dl className="grid grid-cols-1 gap-4 sm:grid-cols-2">
              <Field label="For">{l.customer}</Field>
              <Field label="License">{l.id}</Field>
              <Field label="Ends">
                {l.expires
                  ? `${day(l.expires)}${status.days_left != null && status.days_left >= 0 ? ` (${status.days_left} days)` : ""}`
                  : "No end"}
              </Field>
              <Field label="Production engines">{l.production_nodes}</Field>
              <Field label="Features">{l.features.length ? l.features.join(", ") : "None"}</Field>
              {status.installed_at && (
                <Field label="Installed">
                  {day(status.installed_at)} by {status.installed_by}
                </Field>
              )}
            </dl>
          )}
        </div>
      </Card>
      {isAdmin ? <Install /> : <p className="text-sm text-muted">Installing a license file needs an admin.</p>}
    </div>
  );
}

/** Admin: install a license file, read from disk as text (it's JSON; its signature covers it). */
function Install() {
  const input = useRef<HTMLInputElement>(null);
  const queryClient = useQueryClient();
  const [busy, setBusy] = useState(false);
  const [said, setSaid] = useState<{ ok: boolean; text: string } | null>(null);
  const install = async (file?: File) => {
    if (!file) return;
    setBusy(true);
    setSaid(null);
    try {
      const status = await installLicense(await file.text());
      queryClient.setQueryData(license.queryKey, status);
      setSaid({ ok: true, text: `Installed ${status.license?.id ?? "the license"}: in force now.` });
    } catch (err) {
      setSaid({ ok: false, text: err instanceof ApiError ? err.message : "The engine didn't answer." });
    } finally {
      setBusy(false);
      if (input.current) input.current.value = "";
    }
  };
  return (
    <Card aria-label="Install a license file" className="p-4">
      <p className="mb-3 text-sm">
        Install the file you received (a renewal replaces the one in force). Every engine on this database reads it.
      </p>
      <input
        ref={input}
        type="file"
        accept=".ductus-license,.json,application/json"
        className="sr-only"
        aria-label="License file"
        onChange={(e) => void install(e.target.files?.[0])}
      />
      <Button onClick={() => input.current?.click()} disabled={busy}>
        <Upload aria-hidden />
        {busy ? "Installing…" : "Install a license file"}
      </Button>
      {said && (
        <p role={said.ok ? "status" : "alert"} className={cn("mt-2 text-sm", said.ok ? "text-ok" : "text-bad")}>
          {said.text}
        </p>
      )}
    </Card>
  );
}
