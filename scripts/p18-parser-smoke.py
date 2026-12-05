"""P18 smoke test: PaddleOCR-VL-1.8 region recognition on llama-server.

The parser runs in two stages: PP-DocLayoutV4 (ONNX Runtime) finds the regions, then this
recogniser reads each crop. This script drives the recogniser over HTTP: the whole page with
`OCR:` and (by default) the invoice table area with `Table Recognition:`. The layout stage itself
is covered by `cargo test -p winseek-layout` and by the app's own parse.

Usage (server running with -m PaddleOCR-VL-1.8-GGUF.gguf --mmproj ...):
  python scripts/p18-parser-smoke.py --url http://127.0.0.1:8091 [--image page.png]
  python scripts/p18-parser-smoke.py --url ... --image page.png --crop 100,340,1000,240
"""
import argparse, base64, io, json, sys, time, urllib.request

EXPECT = ["Quarterly Invoice 4471", "Winseek Hardware Ltd", "Graphics card", "1,249.00", "Total due"]
OTSL = ("<fcel>", "<ecel>", "<lcel>", "<ucel>", "<xcel>", "<nl>")


def synth_page():
    from PIL import Image, ImageDraw, ImageFont
    W, H = 1240, 1754
    im = Image.new("RGB", (W, H), "white")
    d = ImageDraw.Draw(im)

    def font(sz):
        for f in ("arial.ttf", "segoeui.ttf", "DejaVuSans.ttf"):
            try:
                return ImageFont.truetype(f, sz)
            except OSError:
                pass
        return ImageFont.load_default()

    d.text((100, 100), "Quarterly Invoice 4471", font=font(56), fill="black")
    d.text((100, 200), "Billed by Winseek Hardware Ltd, 12 Rue des Fleurs, Casablanca.", font=font(28), fill="black")
    d.text((100, 245), "Payment is due within 30 days of the invoice date.", font=font(28), fill="black")
    rows = [("Item", "Qty", "Price"), ("Graphics card", "1", "1,249.00"), ("NVMe drive 2TB", "2", "310.00"),
            ("Total due", "", "1,869.00")]
    y = 340
    for r in rows:
        for x0, cell in zip((100, 700, 900), r):
            d.rectangle([x0, y, x0 + (600 if x0 == 100 else 200), y + 60], outline="black", width=2)
            d.text((x0 + 12, y + 14), cell, font=font(28), fill="black")
        y += 60
    d.text((100, H - 120), "Page 1 of 1", font=font(24), fill="black")
    buf = io.BytesIO()
    im.save(buf, "PNG")
    return buf.getvalue(), "image/png"


def crop(data, box):
    """Crop (x, y, w, h) off the image bytes; needs Pillow."""
    from PIL import Image
    x, y, w, h = box
    im = Image.open(io.BytesIO(data)).convert("RGB").crop((x, y, x + w, y + h))
    buf = io.BytesIO()
    im.save(buf, "PNG")
    return buf.getvalue()


def ask(url, key, data, mime, prompt, max_tokens):
    body = {
        "messages": [{"role": "user", "content": [
            {"type": "image_url", "image_url": {"url": f"data:{mime};base64,{base64.b64encode(data).decode()}"}},
            {"type": "text", "text": prompt}]}],
        "temperature": 0, "top_p": 1, "max_tokens": max_tokens,
        "chat_template_kwargs": {"enable_thinking": False},
    }
    req = urllib.request.Request(f"{url}/v1/chat/completions", json.dumps(body).encode(),
                                 {"Content-Type": "application/json"})
    if key:
        req.add_header("Authorization", f"Bearer {key}")
    t = time.time()
    r = json.loads(urllib.request.urlopen(req, timeout=900).read())
    dt = time.time() - t
    out = r["choices"][0]["message"]["content"]
    u = r.get("usage", {})
    print(f"  {prompt!r}: {dt:.1f}s prompt_tokens={u.get('prompt_tokens')} "
          f"completion_tokens={u.get('completion_tokens')} "
          f"({(u.get('completion_tokens') or 0)/dt:.1f} tok/s overall)")
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--url", default="http://127.0.0.1:8091")
    ap.add_argument("--key")
    ap.add_argument("--image")
    ap.add_argument("--crop", help="x,y,w,h for the table-recognition crop (default: the invoice table)")
    a = ap.parse_args()

    if a.image:
        data = open(a.image, "rb").read()
        mime = "image/png" if a.image.lower().endswith(".png") else "image/jpeg"
        box = tuple(int(v) for v in a.crop.split(",")) if a.crop else None
    else:
        data, mime = synth_page()
        box = (100, 340, 1000, 240)
    fails = 0

    print("OCR:")
    text = ask(a.url, a.key, data, mime, "OCR:", 1024)
    print(text[:2000])
    if not a.image:
        for s in EXPECT:
            ok = s in text
            fails += not ok
            print(f"  [{'PASS' if ok else 'FAIL'}] OCR contains {s!r}")

    if box:
        table = crop(data, box)
        print(f"\nTable Recognition: (crop {box})")
        out = ask(a.url, a.key, table, "image/png", "Table Recognition:", 4096)
        print(out[:2000])
        ok = any(t in out for t in OTSL)
        fails += not ok
        print(f"  [{'PASS' if ok else 'FAIL'}] output is OTSL table markup")
    print(f"\n{'PARSER SMOKE PASS' if not fails else f'PARSER SMOKE FAIL ({fails})'}")
    sys.exit(1 if fails else 0)


if __name__ == "__main__":
    main()
