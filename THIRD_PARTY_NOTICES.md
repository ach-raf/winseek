# Third-party notices

## Windows Settings catalog

`app/src-tauri/resources/windows-settings.json` is Flow Launcher's WindowsSettings list
(`Plugins/Flow.Launcher.Plugin.WindowsSettings/WindowsSettings.json`, dev branch), which itself
originates from Microsoft PowerToys Run. Both projects are MIT licensed:

- Flow Launcher — https://github.com/Flow-Launcher/Flow.Launcher (MIT)
- Microsoft PowerToys — https://github.com/microsoft/PowerToys (MIT)

The JSON file is committed unchanged (apart from being embedded verbatim) so future updates
from upstream stay a plain diff. The launcher's match/scoring algorithm is a Rust port of
Flow Launcher's `Flow.Launcher.Infrastructure/StringMatcher.cs` with the small documented
divergences listed in `app/src-tauri/src/launch/matcher.rs`.

MIT License (both projects):

Permission is hereby granted, free of charge, to any person obtaining a copy of this software
and associated documentation files (the "Software"), to deal in the Software without
restriction, including without limitation the rights to use, copy, modify, merge, publish,
distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the
Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or
substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING
BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

## PaddleOCR-VL-1.8 and PP-DocLayoutV4 (optional download)

The optional document parser is PaddleOCR-VL-1.8 by PaddlePaddle, Apache License 2.0
(https://huggingface.co/PaddlePaddle/PaddleOCR-VL-1.8). winseek downloads the BF16 GGUF conversion
published in PaddlePaddle/PaddleOCR-VL-1.8-GGUF, pinned by sha256 in `crates/llama/manifest.json`.
Its layout stage is PP-DocLayoutV4, also PaddlePaddle, Apache License 2.0; the ONNX export is
downloaded from PaddlePaddle/PP-DocLayoutV4_onnx, pinned the same way. Neither file is bundled.

`crates/layout` is derived from the `pp-doclayoutv4` 0.1.0 crate (Apache License 2.0,
https://github.com/omnidocai/PP-DocLayoutV4): its model pre/post-processing (cubic resize, reading
order, NMS) is vendored line for line. The full Apache License 2.0 text is in
`crates/layout/LICENSE-PP-DOCLAYOUTV4`.

## ONNX Runtime and DirectML (optional download)

The document parser's layout stage runs on Microsoft ONNX Runtime, MIT licensed
(https://github.com/microsoft/onnxruntime). winseek downloads the Microsoft.ML.OnnxRuntime.DirectML
1.22.0 NuGet package and uses `onnxruntime.dll` from it; the version is pinned to the ABI of the
`ort` Rust crate.

DirectML is Microsoft's hardware acceleration library, distributed under Microsoft's own license
terms in the Microsoft.AI.DirectML 1.15.4 NuGet package (https://www.nuget.org/packages/Microsoft.AI.DirectML);
winseek downloads it and uses `DirectML.dll`. Neither runtime is bundled with winseek.

## Qwen3-Reranker-0.6B (optional download)

The optional reranker model is Qwen3-Reranker-0.6B by the Qwen team (Alibaba Cloud), Apache License 2.0
(https://huggingface.co/Qwen/Qwen3-Reranker-0.6B). winseek downloads the Q6_K GGUF conversion published
in the Hugging Face repository Voodisss/Qwen3-Reranker-0.6B-GGUF-llama_cpp, pinned by commit and sha256
in `crates/llama/manifest.json`. The file is not bundled with winseek.
