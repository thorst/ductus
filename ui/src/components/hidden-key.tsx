/**
 * An ordering key, or "hidden" when the engine left it out: keys are usually patient
 * identifiers (an MRN), so they're shown only to people with the `payloads` permission. "hidden"
 * keeps a blank from reading as "this message has no key".
 */
export function HiddenKey({ value, hidden, empty = "" }: { value?: string | null; hidden: boolean; empty?: string }) {
  if (hidden) {
    return (
      <span className="font-sans text-muted" title="Ordering keys need the payloads permission">
        hidden
      </span>
    );
  }
  return <>{value ?? empty}</>;
}
