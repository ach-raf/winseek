import { test } from "node:test";
import assert from "node:assert/strict";
import { boxesForView, boxRect, clampPage, clampView, cleanBoxes, codeLanguage, fenceLanguage, fitScale, formatClock, highlight, isMarkdown, matchRanges, isWordDoc, markTextNodes, pdfRenderWidth, prettyJson, previewSelectionText, previewTerms, seekTarget, tableLabel, toggleActual, zoomAt, type MdNode } from "./previewLogic.ts";

test("clampPage keeps a PDF page inside the document", () => {
  assert.equal(clampPage(3, 10), 3);
  assert.equal(clampPage(0, 10), 1);
  assert.equal(clampPage(-4, 10), 1);
  assert.equal(clampPage(11, 10), 10);
  assert.equal(clampPage(2.9, 10), 2);
  assert.equal(clampPage(5, null), 5);
  assert.equal(clampPage(0, null), 1);
  assert.equal(clampPage(Number.NaN, 7), 1);
  assert.equal(clampPage(9, 0), 9, "an unknown (zero) count does not lock the page to 1");
});

test("pdfRenderWidth rounds up to 100 px and stays within 400..1600", () => {
  assert.equal(pdfRenderWidth(560, 1), 600);
  assert.equal(pdfRenderWidth(560, 1.5), 900);
  assert.equal(pdfRenderWidth(100, 1), 400);
  assert.equal(pdfRenderWidth(0, 1), 400);
  assert.equal(pdfRenderWidth(2000, 2), 1600);
  assert.equal(pdfRenderWidth(500, 0.5), 500, "dpr below 1 is treated as 1");
});

test("previewTerms drops operators, negations, wildcards", () => {
  assert.deepEqual(previewTerms('invoice "due date" !draft ext:pdf *.log Invoice a'), ["invoice", "due", "date", ".log"]);
  assert.deepEqual(previewTerms("  "), []);
});

test("previewTerms drops English stopwords when content words remain", () => {
  assert.deepEqual(previewTerms("find the invoice in the file"), ["invoice"]);
  assert.deepEqual(previewTerms("photo of the cat"), ["cat"]);
  assert.deepEqual(previewTerms("of the in at"), ["of", "the", "in", "at"], "all stopwords: keep them so something still marks");
});

test("isMarkdown picks the extensions that render formatted", () => {
  assert.equal(isMarkdown("md"), true);
  assert.equal(isMarkdown("markdown"), true);
  assert.equal(isMarkdown("MD"), true, "extension case does not matter");
  assert.equal(isMarkdown("mkd"), true);
  assert.equal(isMarkdown("txt"), false);
  assert.equal(isMarkdown("mdx"), false, "MDX is JSX, not plain Markdown");
  assert.equal(isMarkdown(""), false);
});

test("codeLanguage maps extensions to Prism grammars, null when plain", () => {
  assert.equal(codeLanguage("ts"), "typescript");
  assert.equal(codeLanguage("TSX"), "tsx", "extension case does not matter");
  assert.equal(codeLanguage("rs"), "rust");
  assert.equal(codeLanguage("toml"), "toml");
  assert.equal(codeLanguage("bat"), "batch");
  assert.equal(codeLanguage("ps1"), "powershell");
  assert.equal(codeLanguage("sh"), "bash");
  assert.equal(codeLanguage("ini"), "ini");
  assert.equal(codeLanguage("json"), "json");
  assert.equal(codeLanguage("html"), "markup");
  assert.equal(codeLanguage("cs"), "csharp");
  assert.equal(codeLanguage("h"), "c");
  assert.equal(codeLanguage("cpp"), "cpp");
  assert.equal(codeLanguage("txt"), null);
  assert.equal(codeLanguage("log"), null);
  assert.equal(codeLanguage(""), null);
});

test("fenceLanguage maps markdown fence info strings", () => {
  assert.equal(fenceLanguage("rust"), "rust");
  assert.equal(fenceLanguage("python"), "python");
  assert.equal(fenceLanguage("  TS  "), "typescript", "info strings arrive padded");
  assert.equal(fenceLanguage("shell"), "bash");
  assert.equal(fenceLanguage("c++"), "cpp");
  assert.equal(fenceLanguage("golang"), "go");
  assert.equal(fenceLanguage("text"), null, "an unknown fence renders as a plain block");
  assert.equal(fenceLanguage(""), null);
});

test("prettyJson re-indents objects and arrays, leaves everything else raw", () => {
  assert.equal(prettyJson('{"a":1,"b":[2,3]}'), '{\n  "a": 1,\n  "b": [\n    2,\n    3\n  ]\n}');
  assert.equal(prettyJson("[1,2]"), "[\n  1,\n  2\n]");
  assert.equal(prettyJson("42"), null, "a bare scalar reads better raw");
  assert.equal(prettyJson('"hello"'), null);
  assert.equal(prettyJson("{not json"), null);
  assert.equal(prettyJson("function f() {}"), null);
});

test("isWordDoc picks the extensions the docx renderer can show", () => {
  assert.equal(isWordDoc("docx"), true);
  assert.equal(isWordDoc("DOCM"), true, "extension case does not matter");
  assert.equal(isWordDoc("dotx"), true);
  assert.equal(isWordDoc("doc"), false, "the legacy binary format has no small renderer");
  assert.equal(isWordDoc("rtf"), false);
  assert.equal(isWordDoc(""), false);
});

test("previewSelectionText returns the text only when the selection sits in the pane", () => {
  const node = { fake: true };
  const root = { contains: (n: unknown) => n === node } as unknown as Element;
  const inside = { anchorNode: node, toString: () => "selected words" };
  assert.equal(previewSelectionText(inside, root), "selected words");
  const elsewhere = { anchorNode: { fake: "other" }, toString: () => "row text" };
  assert.equal(previewSelectionText(elsewhere, root), "", "a selection outside the pane is not preview text");
  const empty = { anchorNode: node, toString: () => "" };
  assert.equal(previewSelectionText(empty, root), "", "a collapsed selection has no text");
  assert.equal(previewSelectionText(null, root), "");
  assert.equal(previewSelectionText(inside, null), "");
});

test("markTextNodes splits term hits into mark elements, walking nested nodes", () => {
  const text = (value: string): MdNode => ({ type: "text", value });
  const root: MdNode = {
    type: "root",
    children: [
      text("an invoice due soon"),
      { type: "element", tagName: "p", children: [text("pay the invoice"), text("no term here")] },
      { type: "element", tagName: "code", children: [text("invoice_id = 1")] },
    ],
  };
  markTextNodes(root, ["invoice"]);
  assert.ok(root.children!.some((c) => c.type === "element" && c.tagName === "mark"),
    "the top-level hit became a mark element");
  const kids = (tag: string) => root.children!.find((c) => c.type === "element" && c.tagName === tag)!.children!;
  assert.ok(kids("p").some((c) => c.type === "element" && c.tagName === "mark"), "nested elements are walked too");
  assert.equal(kids("p")[2]!.value, "no term here");
  assert.ok(kids("code").some((c) => c.type === "element" && c.tagName === "mark"), "code blocks are marked as well");
});

test("markTextNodes keeps case and leaves term-free trees untouched", () => {
  const root: MdNode = { type: "root", children: [{ type: "text", value: "Search hit" }] };
  markTextNodes(root, ["hit"]);
  assert.equal(root.children!.length, 2, "the hit text node became plain + mark siblings");
  assert.equal(root.children![0]!.value, "Search ");
  const mark = root.children![1]!;
  assert.equal(mark.type, "element");
  assert.equal(mark.tagName, "mark");
  assert.equal(mark.children![0]!.value, "hit", "the matched case is kept");

  const empty: MdNode = { type: "root", children: [{ type: "text", value: "unchanged" }] };
  markTextNodes(empty, []);
  assert.equal(empty.children![0]!.value, "unchanged", "no terms: no walk");
});

test("highlight marks case-insensitive matches and keeps the text intact", () => {
  const { segments, hits } = highlight("Invoice due. invoice DUE", ["invoice", "due"]);
  assert.equal(hits, 4);
  assert.equal(segments.map((s) => s.text).join(""), "Invoice due. invoice DUE");
  assert.deepEqual(segments.filter((s) => s.hit).map((s) => s.text), ["Invoice", "due", "invoice", "DUE"]);
  assert.deepEqual(highlight("a.b", ["a.b"]).segments, [{ text: "a.b", hit: true }]); // regex chars are escaped
  assert.equal(highlight("x".repeat(10), ["x"], 3).hits, 3);
  assert.deepEqual(highlight("text", []).segments, [{ text: "text", hit: false }]);
});

test("matchRanges gives the offsets highlight() splits on — one matcher, two views", () => {
  const text = "Invoice due. invoice DUE";
  const { ranges, hits } = matchRanges(text, ["invoice", "due"]);
  assert.equal(hits, 4);
  assert.deepEqual(ranges.map(([s, e]) => text.slice(s, e)), ["Invoice", "due", "invoice", "DUE"]);
  assert.deepEqual(matchRanges("", ["x"]).ranges, []);
  assert.deepEqual(matchRanges("abc", []).ranges, []);
  assert.deepEqual(matchRanges("aXb", ["a.b"]).ranges, []); // regex chars are escaped, so no match
});

test("fit never enlarges, handles empty sizes", () => {
  assert.equal(fitScale(400, 300, 800, 600), 0.5);
  assert.equal(fitScale(400, 300, 100, 50), 1);
  assert.equal(fitScale(400, 300, 0, 0), 1);
});

test("zoomAt keeps the point under the cursor fixed and respects limits", () => {
  const [cw, ch, iw, ih] = [400, 300, 800, 600];
  const fit = fitScale(cw, ch, iw, ih); // 0.5
  const v0 = { s: fit, tx: 0, ty: 0 };
  // can't zoom out below fit
  assert.equal(zoomAt(v0, 0.5, 0, 0, fit, cw, ch, iw, ih).s, fit);
  // zoom in at the stage centre: stays centred
  const c = zoomAt(v0, 2, 0, 0, fit, cw, ch, iw, ih);
  assert.deepEqual([c.s, c.tx, c.ty], [1, 0, 0]);
  // zoom 2x about (100, 50): image point under the cursor stays under it
  const z = zoomAt({ s: 1, tx: 0, ty: 0 }, 1.5, 100, 50, fit, cw, ch, iw, ih);
  assert.equal(z.s, 1.5);
  assert.ok(Math.abs((100 - z.tx) / z.s - 100) < 1e-9 && Math.abs((50 - z.ty) / z.s - 50) < 1e-9);
  assert.equal(zoomAt(v0, 1e9, 0, 0, fit, cw, ch, iw, ih).s, 32);
});

test("clampView keeps a larger image covering the stage, centres a smaller one", () => {
  assert.deepEqual(clampView({ s: 1, tx: 999, ty: -999 }, 400, 300, 800, 600), { s: 1, tx: 200, ty: -150 });
  assert.deepEqual(clampView({ s: 0.5, tx: 50, ty: 50 }, 400, 300, 800, 600), { s: 0.5, tx: 0, ty: 0 });
});

test("cleanBoxes drops unusable boxes and clamps the rest into the image", () => {
  assert.deepEqual(cleanBoxes(null), []);
  assert.deepEqual(cleanBoxes(undefined), []);
  assert.deepEqual(cleanBoxes([{ x: 0.1, y: 0.2, w: 0.3, h: 0.1 }]), [{ x: 0.1, y: 0.2, w: 0.3, h: 0.1 }]);
  assert.deepEqual(cleanBoxes([{ x: Number.NaN, y: 0, w: 0.1, h: 0.1 }, { x: 0, y: 0, w: Infinity, h: 0.1 }]), []);
  assert.deepEqual(cleanBoxes([{ x: 0.5, y: 0.5, w: 0, h: 0.2 }, { x: 0.5, y: 0.5, w: 0.2, h: -1 }]), [], "empty boxes");
  assert.deepEqual(cleanBoxes([{ x: 0.9, y: 0.95, w: 0.5, h: 0.5 }]), [{ x: 0.9, y: 0.95, w: 0.1, h: 0.05 }], "cut at the edge");
  assert.deepEqual(cleanBoxes([{ x: -0.2, y: 0.1, w: 0.5, h: 0.1 }]), [{ x: 0, y: 0.1, w: 0.3, h: 0.1 }], "negative start");
  assert.deepEqual(cleanBoxes([{ x: 0.1, y: 0.1, w: 0.0001, h: 0.0001 }]), [{ x: 0.1, y: 0.1, w: 0.004, h: 0.004 }], "tiny boxes stay visible");
  assert.equal(cleanBoxes([{ x: 5, y: 5, w: 1, h: 1 }]).length, 0, "entirely outside");
});

test("boxRect gives padded percentages that stay inside the image", () => {
  assert.deepEqual(boxRect({ x: 0.1, y: 0.2, w: 0.5, h: 0.1 }, 0), { left: "10%", top: "20%", width: "50%", height: "10%" });
  assert.deepEqual(boxRect({ x: 0.1, y: 0.2, w: 0.5, h: 0.1 }, 0.01), { left: "9%", top: "19%", width: "52%", height: "12%" });
  assert.deepEqual(boxRect({ x: 0, y: 0, w: 1, h: 1 }, 0.05), { left: "0%", top: "0%", width: "100%", height: "100%" });
  assert.deepEqual(boxRect({ x: 0.9, y: 0.9, w: 0.1, h: 0.1 }, 0.02), { left: "88%", top: "88%", width: "12%", height: "12%" });
});

test("boxes show on images always and on a PDF page only for the hit's page", () => {
  const b = [{ x: 0.1, y: 0.1, w: 0.2, h: 0.1 }];
  assert.equal(boxesForView(b, null, null).length, 1, "an image has no page");
  assert.equal(boxesForView(b, 3, null).length, 1);
  assert.equal(boxesForView(b, 3, 3).length, 1, "the hit's page");
  assert.equal(boxesForView(b, 3, 4).length, 0, "another page");
  assert.equal(boxesForView(b, null, 2).length, 0, "no page in the hit");
  assert.equal(boxesForView(b, undefined, 1).length, 0);
  assert.equal(boxesForView(null, 3, 3).length, 0);
});

test("tableLabel counts rows and columns of the tab-separated text", () => {
  assert.equal(tableLabel(0, "a\tb\tc\n1\t2\t3\n4\t5\t6"), "Table 1: 3 rows × 3 columns");
  assert.equal(tableLabel(1, "only"), "Table 2: 1 row × 1 column");
  assert.equal(tableLabel(2, "a\tb\n1"), "Table 3: 2 rows × 2 columns", "the widest row counts");
  assert.equal(tableLabel(0, ""), "Table 1");
});

test("double click toggles fit and 1:1", () => {
  assert.deepEqual(toggleActual({ s: 0.5, tx: 3, ty: 4 }, 0.5), { s: 1, tx: 0, ty: 0 });
  assert.deepEqual(toggleActual({ s: 1, tx: 3, ty: 4 }, 0.5), { s: 0.5, tx: 0, ty: 0 });
  assert.deepEqual(toggleActual({ s: 1, tx: 0, ty: 0 }, 1), { s: 1, tx: 0, ty: 0 });
});

test("keyboard zoom about the centre keeps the centre point fixed", async () => {
  const { clampView, fitScale, zoomAt } = await import("./previewLogic.ts");
  const [cw, ch, iw, ih] = [400, 300, 800, 600];
  const fit = fitScale(cw, ch, iw, ih);
  const v0 = clampView({ s: 1, tx: 150, ty: 40 }, cw, ch, iw, ih);
  const z = zoomAt(v0, 1.25, 0, 0, fit, cw, ch, iw, ih);
  // the IMAGE point under the stage centre (iw/2 - tx/s) is the same before and after
  const pt = (v: { s: number; tx: number }) => iw / 2 - v.tx / v.s;
  assert.ok(Math.abs(pt(v0) - pt(z)) < 1e-9, `${pt(v0)} vs ${pt(z)}`);
  assert.equal(z.s, 1.25);
});

test("pan step is a fraction of the stage and clamps like a drag", async () => {
  const { clampView, fitScale } = await import("./previewLogic.ts");
  const [cw, ch, iw, ih] = [400, 300, 800, 600];
  const s = 2; // zoomed in; limits are +/- (800*2 - 400)/2 = 600 and +/- (600*2 - 300)/2 = 450
  const pan = (tx: number, ty: number, dx: number, dy: number) =>
    clampView({ s, tx: tx + dx * cw * 0.1, ty: ty + dy * ch * 0.1 }, cw, ch, iw, ih);
  // +10 % right / -10 % up from an interior view: moves, no clamp
  assert.deepEqual(pan(100, 100, 1, -1), { s, tx: 140, ty: 70 });
  // from the right edge, another +10 % stays clamped
  assert.deepEqual(pan(600, 0, 1, 0), { s, tx: 600, ty: 0 });
  // zoomed out to fit: nothing to pan, recentred
  const fitted = clampView({ s: fitScale(cw, ch, iw, ih), tx: 500, ty: 500 }, cw, ch, iw, ih);
  assert.deepEqual([fitted.tx, fitted.ty], [0, 0]);
});

test("kindLabel, crumbParts, driveOf", async () => {
  const m = await import("./previewLogic.ts");
  assert.equal(m.kindLabel("pdf", "pdf", false), "PDF document");
  assert.equal(m.kindLabel("image", "png", false), "PNG image", "the extension names the type");
  assert.equal(m.kindLabel("image", "", false), "Image");
  assert.equal(m.kindLabel("video", "mp4", false), "MP4 video");
  assert.equal(m.kindLabel("audio", "flac", false), "FLAC audio");
  assert.equal(m.kindLabel("other", "zip", false), "ZIP file");
  assert.equal(m.kindLabel(null, "", true), "Folder");
  assert.equal(m.kindLabel("other", "", false), "File");
  assert.equal(m.extOf("a.b.txt"), "txt");
  assert.equal(m.extOf(".gitignore"), "");
  const bs = String.fromCharCode(92);
  const P = (...a: string[]) => a.join(bs);
  assert.deepEqual(m.crumbParts(P("C:", "Users", "jo", "Documents", "Taxes", "a.pdf"), false), ["Documents", "Taxes"]);
  assert.deepEqual(m.crumbParts(P("C:", "Users", "jo", "a.pdf"), false), ["Home"]);
  assert.deepEqual(m.crumbParts(P("D:", "Work", "Proj"), true), ["D:", "Work", "Proj"]);
  assert.equal(m.driveOf(P("d:", "x")), "D:");
  assert.equal(m.driveOf(P("", "", "srv", "share")), "");
});

test("formatClock shows a position as m:ss or h:mm:ss", () => {
  assert.equal(formatClock(0), "0:00");
  assert.equal(formatClock(7.9), "0:07");
  assert.equal(formatClock(83), "1:23");
  assert.equal(formatClock(3723), "1:02:03");
  assert.equal(formatClock(-5), "0:00");
  assert.equal(formatClock(NaN), "0:00");
});

test("seekTarget: no anchor means no seek, an anchor past the end is held inside the clip", () => {
  assert.equal(seekTarget(null, 100), null);
  assert.equal(seekTarget(undefined, 100), null);
  assert.equal(seekTarget(0, 100), null, "the start of the clip needs no seek");
  assert.equal(seekTarget(-3, 100), null);
  assert.equal(seekTarget(NaN, 100), null);
  assert.equal(seekTarget(42.5, 100), 42.5);
  assert.equal(seekTarget(120, 100), 100, "clip shorter than the anchor");
  assert.equal(seekTarget(42.5, NaN), 42.5, "duration not known yet");
  assert.equal(seekTarget(42.5, 0), 42.5);
});
