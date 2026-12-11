#!/usr/bin/env python3
"""Write sdk/src/segments-v25.ts: the HL7 v2.5 segments sdk/src/schema.ts doesn't define by hand.

    python3 -I scripts/dev/hl7-segments.py <hl7apy>/hl7apy/v2_5

From hl7apy's v2.5 tables (https://github.com/crs4/hl7apy, MIT licence, credited in
docs/reference/libraries.md): each segment's fields with their data types, and the composite data
types those use that schema.ts doesn't have. hl7apy's files are read as text, never imported.
Segment titles are ours (hl7apy has none), below. The hand-written segments and data types in
schema.ts win: nothing here changes how an existing one reads (1.0.1, decisions.md "1.0 plan").

Run once per HL7 version we take; the output is committed and checked by sdk/tests/schema.test.ts.
"""
import json
import re
import sys
from pathlib import Path

# hl7apy's licence, carried by the generated file (the MIT License asks for it with the data).
HL7APY_LICENSE = """Copyright (c) 2012-2018, CRS4

Permission is hereby granted, free of charge, to any person obtaining a copy of
this software and associated documentation files (the "Software"), to deal in
the Software without restriction, including without limitation the rights to
use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of
the Software, and to permit persons to whom the Software is furnished to do so,
subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS
FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER
IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN
CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE."""

# Segment titles, from the v2.5 standard's chapters.
TITLES = {
    "ABS": "Abstract", "ACC": "Accident", "ADD": "Addendum", "AFF": "Professional Affiliation",
    "APR": "Appointment Preferences", "ARQ": "Appointment Request", "AUT": "Authorization Information",
    "BHS": "Batch Header", "BLC": "Blood Code", "BLG": "Billing", "BPO": "Blood Product Order",
    "BPX": "Blood Product Dispense Status", "BTS": "Batch Trailer", "BTX": "Blood Product Transfusion/Disposition",
    "CDM": "Charge Description Master", "CER": "Certificate Detail", "CM0": "Clinical Study Master",
    "CM1": "Clinical Study Phase Master", "CM2": "Clinical Study Schedule Master", "CNS": "Clear Notification",
    "CON": "Consent", "CSP": "Clinical Study Phase", "CSR": "Clinical Study Registration",
    "CSS": "Clinical Study Data Schedule", "CTD": "Contact Data", "CTI": "Clinical Trial Identification",
    "DB1": "Disability", "DRG": "Diagnosis Related Group", "DSC": "Continuation Pointer", "DSP": "Display Data",
    "ECD": "Equipment Command", "ECR": "Equipment Command Response", "EDU": "Educational Detail",
    "EQL": "Embedded Query Language", "EQP": "Equipment/Log Service", "EQU": "Equipment Detail",
    "ERQ": "Event Replay Query", "FAC": "Facility", "FHS": "File Header", "FTS": "File Trailer",
    "GOL": "Goal Detail", "GP1": "Grouping/Reimbursement - Visit", "GP2": "Grouping/Reimbursement - Procedure Line Item",
    "IAM": "Patient Adverse Reaction Information", "IIM": "Inventory Item Master",
    "IN3": "Insurance Additional Information, Certification", "INV": "Inventory Detail",
    "IPC": "Imaging Procedure Control", "ISD": "Interaction Status Detail", "LAN": "Language Detail",
    "LCC": "Location Charge Code", "LCH": "Location Characteristic", "LDP": "Location Department",
    "LOC": "Location Identification", "LRL": "Location Relationship", "MFA": "Master File Acknowledgment",
    "NCK": "System Clock", "NDS": "Notification Detail", "NPU": "Bed Status Update",
    "NSC": "Application Status Change", "NST": "Application Control Level Statistics",
    "ODS": "Dietary Orders, Supplements, and Preferences", "ODT": "Diet Tray Instructions",
    "OM1": "General Segment", "OM2": "Numeric Observation", "OM3": "Categorical Service/Test/Observation",
    "OM4": "Observations that Require Specimens", "OM5": "Observation Batteries (Sets)",
    "OM6": "Observations that are Calculated from Other Observations", "OM7": "Additional Basic Attributes",
    "ORG": "Practitioner Organization Unit", "OVR": "Override", "PCR": "Possible Causal Relationship",
    "PDA": "Patient Death and Autopsy", "PDC": "Product Detail Country", "PEO": "Product Experience Observation",
    "PES": "Product Experience Sender", "PRA": "Practitioner Detail", "PRB": "Problem Details",
    "PRC": "Pricing", "PRD": "Provider Data", "PSH": "Product Summary Header", "PTH": "Pathway",
    "QAK": "Query Acknowledgment", "QID": "Query Identification", "QPD": "Query Parameter Definition",
    "QRD": "Original-Style Query Definition", "QRF": "Original-Style Query Filter",
    "QRI": "Query Response Instance", "RCP": "Response Control Parameter", "RDF": "Table Row Definition",
    "RDT": "Table Row Data", "RF1": "Referral Information", "RGS": "Resource Group",
    "RMI": "Risk Management Incident", "RQ1": "Requisition Detail-1", "RQD": "Requisition Detail",
    "RXC": "Pharmacy/Treatment Component Order", "RXD": "Pharmacy/Treatment Dispense",
    "RXG": "Pharmacy/Treatment Give", "SAC": "Specimen Container Detail", "SFT": "Software Segment",
    "SID": "Substance Identifier", "SPR": "Stored Procedure Request Definition", "STF": "Staff Identification",
    "TCC": "Test Code Configuration", "TCD": "Test Code Detail", "TQ2": "Timing/Quantity Relationship",
    "UB1": "UB82", "UB2": "UB92 Data", "URD": "Results/Update Definition", "URS": "Unsolicited Selection",
    "VAR": "Variance", "VTQ": "Virtual Table Query Request",
}

# Words kept in capitals in a field's name; small words kept lower case.
UPPER = {"ID", "NDC", "UPIN", "DEA", "SSN", "HL7", "ICD", "CPT", "DRG", "CLIA", "MRN", "PO", "OID", "URL",
         "UB82", "UB92", "MIME", "RX", "LOINC", "NUBC", "CMS", "HCPCS", "DME", "SOP", "QRY", "VIP", "CE",
         "EDI", "FDA", "MFN", "ACK", "ADT", "ORM", "ORU", "QRY", "NTE", "OBX", "OBR", "RXA", "IV", "II", "III", "IVD", "DSM", "AMA", "ASA", "OB", "UB", "PPS", "APC", "ICU"}
SMALL = {"OF", "AND", "OR", "THE", "FOR", "TO", "IN", "BY", "ON", "AT", "A", "AN", "WITH", "PER", "FROM", "AS"}


def title(name: str, segments: set[str]) -> str:
    """`DATE_TIME_OF_ATTESTATION` → `Date/Time of Attestation`; `SET_ID_PID` → `Set ID - PID`; a segment code ends a name only."""
    # hl7apy has a few names with a space inside a word (`INACTIVATIO N_DATE`).
    parts = [w for w in name.replace(" ", "").replace("DATE_TIME", "DATE/TIME").split("_") if w]
    words = []
    for i, w in enumerate(parts):
        if w in segments and i == len(parts) - 1 and i > 0:
            words.append("- " + w)
        elif w in UPPER or (any(c.isdigit() for c in w) and sum(c.isalpha() for c in w) <= 3):
            words.append(w)
        elif w in SMALL and i > 0:
            words.append(w.lower())
        else:
            words.append("/".join(p.capitalize() for p in w.split("/")))
    return " ".join(words)


def entries(text: str, table: str) -> dict[str, tuple[str, str, str]]:
    """`NAME: (kind, type, long name)` from hl7apy's FIELDS or DATATYPES (entries may span lines)."""
    pattern = r"'(\w+)': [\(\[]\s*'(leaf|sequence)',\s*[^,]+,\s*'([^']+)',\s*'([^']+)'"
    return {m[1]: (m[2], m[3], m[4]) for m in re.finditer(pattern, text)}


def main(v25: Path) -> None:
    root = Path(__file__).resolve().parents[2]
    schema = (root / "sdk/src/schema.ts").read_text()
    hand_segments = set(re.findall(r"^  ([A-Z0-9]{3}): \[", schema.split("export const DATATYPES")[0], re.M))
    hand_types = set(re.findall(r"^  ([A-Z0-9]{2,3}): \[", schema.split("export const DATATYPES")[1], re.M))
    primitives = set(re.findall(r'"(\w+)"', re.search(r"PRIMITIVES[^=]*= \[([^\]]*)\]", schema)[1]))

    fields = entries((v25 / "fields.py").read_text(), "FIELDS")
    components = entries((v25 / "datatypes.py").read_text(), "DATATYPES")
    structs = {
        m[1]: re.findall(r"\('(\w+)', DATATYPES\['\w+'\]", m[2])
        for m in re.finditer(r"^    '(\w+)': \(\s*(.*?),\),\n", (v25 / "datatypes.py").read_text().split("DATATYPES_STRUCTS")[1], re.M | re.S)
    }
    segments = {
        m[1]: re.findall(r"\('(\w+)', FIELDS\['\w+'\]", m[2])
        for m in re.finditer(r"^    '([A-Z0-9]{3})': \('sequence',\s*\((.*?)\)\),", (v25 / "segments.py").read_text(), re.M | re.S)
    }
    all_segments = set(segments)
    new = sorted(s for s in segments if s not in hand_segments)
    missing_titles = [s for s in new if s not in TITLES]
    if missing_titles:
        sys.exit(f"no title for {missing_titles}: add them to TITLES")

    out_segments, wanted, leaves = {}, set(), set()
    for s in new:
        defs = []
        for f in segments[s]:
            kind, typ, long = fields[f]
            defs.append((title(long, all_segments), typ))
            if kind == "sequence" and typ not in primitives:
                wanted.add(typ)
            if kind == "leaf" and typ not in primitives:
                leaves.add(typ)
        out_segments[s] = defs
    if leaves:
        print(f"read as Field (not primitives in schema.ts): {sorted(leaves)}")
    # Composite types the new segments use, and those theirs use, that schema.ts lacks.
    out_types, todo = {}, sorted(wanted - hand_types)
    while todo:
        t = todo.pop()
        if t in out_types or t in hand_types or t not in structs:
            continue
        defs = []
        for c in structs[t]:
            kind, typ, long = components[c]
            defs.append((title(long, all_segments), typ))
            if kind == "sequence" and typ not in primitives and typ not in hand_types and typ not in out_types:
                todo.append(typ)
        out_types[t] = defs

    def table(name: str, doc: str, rows: dict) -> str:
        # Each entry is one string, `name^TYPE|name^TYPE`, split the first time it's read (schema.ts's
        # `lazily`): an isolate builds only the definitions its messages use, and a string costs
        # the heap far less than the arrays or a function per entry did.
        for v in rows.values():
            assert not any(set("^|") & set(n + t) for n, t in v), v
        body = "".join(f"  {k}: {json.dumps('|'.join(f'{n}^{t}' for n, t in v))},\n" for k, v in rows.items())
        return f"/** {doc} */\nexport const {name}: Record<string, string> = {{\n{body}}};\n"

    titles = "".join(f"  {s}: {TITLES[s]!r},\n".replace(chr(39), chr(34)) for s in new)
    text = (
        "// Generated by scripts/dev/hl7-segments.py from hl7apy's HL7 v2.5 tables: don't edit.\n"
        "// The segments and data types sdk/src/schema.ts doesn't define by hand; schema.ts's win.\n"
        "//\n"
        "// The field names and data types below come from hl7apy (https://github.com/crs4/hl7apy):\n"
        "//\n"
        + "".join(f"//   {line}".rstrip() + "\n" for line in HL7APY_LICENSE.splitlines())
        + "\n"
        'import type { FieldDef } from "./schema.ts";\n\n'
        f"/** Each segment's title. */\nexport const MORE_SEGMENT_NAMES: Record<string, string> = {{\n{titles}}};\n\n"
        + table("MORE_SEGMENTS", "[field name, data type], index 0 = field 1.", out_segments)
        + "\n"
        + table("MORE_DATATYPES", "Composite data types and their components.", dict(sorted(out_types.items())))
    )
    (root / "sdk/src/segments-v25.ts").write_text(text)
    print(f"{len(new)} segments, {len(out_types)} data types: sdk/src/segments-v25.ts")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(Path(sys.argv[1]))
