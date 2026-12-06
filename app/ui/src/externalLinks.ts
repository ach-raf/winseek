/** Link clicks inside the app never navigate the webview. Previewed content (Markdown documents,
 *  Word hyperlinks, autolinks) renders real <a href> elements, and WebView2 would replace the
 *  app's own page with the target — there is no Back button to return. Every click is caught in
 *  the capture phase: web/mail links hand off to the default browser, in-page anchors keep their
 *  jump, and anything else is swallowed. */

/** The URL a clicked link should open in the default browser, or null when it is not an external
 *  link (`#heading`, a relative path, `javascript:` …) — those never leave the app either way. */
export function externalTarget(href: string | null | undefined): string | null {
  const t = href?.trim() ?? "";
  return /^(https?:\/\/|mailto:).+$/i.test(t) ? t : null;
}

/** Catch every link click for the whole window (the popup and the library load this same bundle).
 *  Returns the remover. */
export function installExternalLinks(open: (url: string) => void): () => void {
  const onClick = (e: MouseEvent) => {
    const el = e.target instanceof Element ? e.target : null;
    const a = el?.closest("a[href]");
    if (!a) return;
    const href = a.getAttribute("href")?.trim() ?? "";
    if (href.startsWith("#")) return; // same page: the heading jump is the point
    e.preventDefault(); // never let the webview navigate away from the app
    const url = externalTarget(href);
    if (url) open(url);
    else console.info("[links] not opening", href);
  };
  document.addEventListener("click", onClick, true);
  document.addEventListener("auxclick", onClick, true); // middle click
  return () => {
    document.removeEventListener("click", onClick, true);
    document.removeEventListener("auxclick", onClick, true);
  };
}
