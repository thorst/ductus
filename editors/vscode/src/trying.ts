import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import * as vscode from "vscode";
import type { Finder } from "./binary";
import { firstParagraph, fixtureExtension, fixtureName } from "./lines";
import { pickInterface } from "./message";
import { run } from "./process";
import { type Projects, chooseRoot, interfaceOf } from "./projects";
import { environment } from "./settings";

/**
 * The playground in the editor (1.1.5). **Ductus: Try this message**: the open file (or the
 * selection) through an interface's code with `ductus try`, sending nothing, its answer in the
 * "Ductus try" output. **Ductus: Save as fixture**: the same text into the interface's
 * `fixtures/`, opened, with a reminder that fixtures are in Git (no real patients). Nothing runs
 * until a command is given.
 */
export class Trying implements vscode.Disposable {
  private readonly disposables: vscode.Disposable[] = [];
  private readonly report: vscode.OutputChannel;

  constructor(
    private readonly binary: Finder,
    private readonly projects: Projects,
    private readonly log: vscode.LogOutputChannel,
  ) {
    this.report = vscode.window.createOutputChannel("Ductus try");
    this.disposables.push(
      this.report,
      vscode.commands.registerCommand("ductus.tryMessage", () => this.tryCommand()),
      vscode.commands.registerCommand("ductus.saveFixture", () => this.saveCommand()),
    );
  }

  dispose() {
    this.disposables.forEach((d) => d.dispose());
  }

  /** The message: the selection, else the whole open document. */
  private message(): { text: string; file?: string } | undefined {
    const editor = vscode.window.activeTextEditor;
    if (!editor) return undefined;
    const selected = editor.document.getText(editor.selection);
    const text = selected.trim() ? selected : editor.document.getText();
    if (!text.trim()) return undefined;
    const file = editor.document.uri.scheme === "file" ? editor.document.uri.fsPath : undefined;
    return { text, file };
  }

  private async target(title: string): Promise<{ root: string; iface: string } | undefined> {
    const uri = vscode.window.activeTextEditor?.document.uri;
    const root = await chooseRoot(this.projects, uri?.scheme === "file" ? uri : undefined, title, "The project");
    if (!root) return undefined;
    const file = uri?.scheme === "file" ? uri.fsPath : undefined;
    const iface = (file && interfaceOf(root, file)) || (await pickInterface(root, title, "The interface to try it on"));
    return iface ? { root, iface } : undefined;
  }

  private async tryCommand() {
    const title = "Try this message";
    const message = this.message();
    if (!message) {
      void vscode.window.showWarningMessage(`${title}: open the message (or select it) first.`);
      return;
    }
    const where = await this.target(title);
    if (!where) return;
    const done = await this.run(where.root, where.iface, message.text);
    if (done) void vscode.window.showErrorMessage(`Ductus: try on ${where.iface}: ${done}`);
  }

  /** `ductus try` on `text` (written to a temporary file, removed after); the reason it failed, if it did. */
  async run(root: string, iface: string, text: string): Promise<string | undefined> {
    const binary = await this.binary.get();
    if (!binary) return "no `ductus` to run it with (see the output)";
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "ductus-try-"));
    const file = path.join(dir, `message.${fixtureExtension(text)}`);
    fs.writeFileSync(file, text);
    const args = ["try", path.join("interfaces", iface), file, "--env", environment()];
    this.report.clear();
    this.report.show(true);
    this.report.appendLine(`$ ductus try ${iface} <the message> --env ${environment()}`);
    try {
      const ended = await run(binary.path, args, root, {
        line: (l) => this.report.appendLine(l),
        stderr: (t) => this.report.append(t),
      });
      this.log.info(`try: ductus ${args.join(" ")} (${ended.ms} ms, exit ${ended.code ?? ended.signal})`);
      if (ended.code === 0) return undefined;
      return (
        ended.error?.message ?? (firstParagraph(ended.stderr) || `ductus ended with ${ended.code ?? ended.signal}`)
      );
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  }

  private async saveCommand() {
    const title = "Save as fixture";
    const message = this.message();
    if (!message) {
      void vscode.window.showWarningMessage(`${title}: open the message (or select it) first.`);
      return;
    }
    const where = await this.target(title);
    if (!where) return;
    const dir = path.join(where.root, "interfaces", where.iface, "fixtures");
    const name = await vscode.window.showInputBox({
      title,
      prompt: `A file in ${where.iface}/fixtures/ (tests read it with fixture("…"), hl7("…") or input("…"))`,
      value: fixtureName(dir, message.text),
      validateInput: (v) =>
        !v.trim() || /[\\/]/.test(v) || v.startsWith(".")
          ? "A file name, without a folder"
          : fs.existsSync(path.join(dir, v))
            ? `${v} exists: choose another name`
            : undefined,
    });
    if (!name) return;
    fs.mkdirSync(dir, { recursive: true });
    const saved = path.join(dir, name.trim());
    fs.writeFileSync(saved, message.text);
    await vscode.window.showTextDocument(vscode.Uri.file(saved));
    void vscode.window.showWarningMessage(
      `Saved ${where.iface}/fixtures/${name.trim()}. Fixtures go into Git: replace names, identifiers and dates with made-up ones before you commit it.`,
    );
  }
}
