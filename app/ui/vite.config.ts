import { defineConfig } from "vite";
import react, { reactCompilerPreset } from "@vitejs/plugin-react";
import babel from "@rolldown/plugin-babel";
import wasm from "vite-plugin-wasm";

export default defineConfig({
  // `wasm()` lets the calculator (fend, compiled to wasm) load as an ES module.
  // React Compiler: automatic memoization (the manual useCallback/useMemo web stays but stops
  // being load-bearing). plugin-react 6 no longer takes a `babel` option; the compiler runs
  // through its own Babel pass, and the default target is React 19 (no runtime helpers package).
  plugins: [wasm(), react(), babel({ presets: [reactCompilerPreset()] })],
  clearScreen: false,
  server: { port: 5173, strictPort: true },
  build: { target: "es2022", outDir: "dist", emptyOutDir: true },
});
