# The advisory template

For a GitHub security advisory (dev-guide/security.md, "Answering a vulnerability"). The reader is
someone who runs Ductus and has five minutes: first whether they're affected, then what to do today.
Drafts stay in `ductus-enterprise/planning/advisories/` until the release that fixes them is out.

Form fields: ecosystem `other`, package `ductus`; affected `< 0.9.0` (or `>= 0.6.0, < 0.9.0`: check
the tags, don't guess); patched `0.9.0`; severity by the rule in `docs/operate/security.md#the-audit`,
with the CVSS 4.0 vector when the network reaches it; CWE; from 1.0 on, a CVE requested for high and
critical (before that nobody runs it in production, and the advisory is enough).

```markdown
**<What someone can do, to what, from where, in one sentence.>**

**Are you affected?** <Versions, and the configuration it needs. Then who isn't, and why.>

**Until you upgrade:** <The setting that avoids it, as YAML; or "nothing avoids it". What that costs.>

**Fixed in <version>.** <What changed, and anything the upgrade needs from you.>

**Were you hit?** <What it leaves in the log, the audit log or the monitoring; or "it leaves no trace".>

**Found by** <name, or "the project's own audit">, <date>. <Upstream advisory, if it's a library's.>
```

Say what's known, not what's feared: no "may potentially". No exploit in the text; the test that
fails without the fix is public, and that's enough for a researcher. A library's vulnerability that
can't reach Ductus gets no advisory, only its reason in `deny.toml`; when people will ask (it's in
the news), add a line to the release notes: "not affected, because …".
