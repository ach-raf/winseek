// The search box's calculator: chained arithmetic, percentages, and unit / temperature
// conversions, evaluated by fend (MIT) compiled to WebAssembly. One evaluator for the whole
// UI — no second hand-rolled parser.
//
// Currency is deliberately NOT initialised: no exchange rates ship with the app, so
// "100 usd in eur" fails like any other unknown unit and stays a normal file search.
//
// The wasm module is loaded lazily (the popup must paint before 500 KB of wasm compiles);
// until it is ready fendCalc answers null and the search behaves exactly as before.

type Evaluate = (input: string, timeoutMs: number) => string;

let evaluate: Evaluate | null = null;
let loading: Promise<void> | null = null;

/** Load the wasm once. Resolves even when it fails (calculations stay off, search works). */
export function preloadFend(): Promise<void> {
  if (evaluate) return Promise.resolve();
  if (!loading) {
    loading = import("fend-wasm")
      .then((m) => {
        evaluate = m.evaluateFendWithTimeout;
      })
      .catch((e: unknown) => {
        // Not fatal: the search box simply has no calculator. Surface it instead of hiding it.
        console.warn("winseek: calculator wasm failed to load; calculations are disabled", e);
        loading = null;
      });
  }
  return loading;
}

/** fend's errors all start with "Error:"; they mean "not a calculation", not a result. */
const FEND_ERROR = /^Error:/;
/** A single keystroke must never evaluate a pathological expression. */
const TIMEOUT_MS = 100;

/** Cheap gate before touching wasm: a calculation needs a digit ("in", "m", "test" are searches). */
export function calcCandidate(text: string): boolean {
  const s = text.trim();
  return s.length > 0 && s.length <= 200 && /\d/.test(s);
}

/** The result for the calc card, or null when the text is not (valid) arithmetic/units. */
export function fendCalc(text: string): string | null {
  const s = text.trim();
  if (!evaluate || !calcCandidate(s)) return null;
  try {
    const out = evaluate(s, TIMEOUT_MS).trim();
    if (!out || FEND_ERROR.test(out) || out.length > 200) return null;
    return out;
  } catch (e) {
    console.warn("winseek: calculator failed on", JSON.stringify(s), e);
    return null;
  }
}
