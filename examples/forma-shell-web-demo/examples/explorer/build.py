"""Build an offline component explorer from the workspace's locked wasm-bindgen."""
import base64
from pathlib import Path
from subprocess import run

here = Path(__file__).resolve().parent
workspace = here.parents[3]
out = workspace / "target" / "explorer"
out.mkdir(parents=True, exist_ok=True)
target = "wasm32-unknown-unknown"
run(["cargo", "build", "--locked", "-p", "forma-shell-web-demo", "--example", "explorer",
     "--release", "--target", target, "--target-dir", "target"], cwd=workspace, check=True)
run(["wasm-bindgen", "--target", "no-modules", "--out-dir", out,
     f"target/{target}/release/examples/explorer.wasm"], cwd=workspace, check=True)
html = (here / "index.html").read_text(encoding="utf-8")
glue = (out / "explorer.js").read_text(encoding="utf-8")
binary = base64.b64encode((out / "explorer_bg.wasm").read_bytes()).decode("ascii")
(out / "index.html").write_text(html.replace("/* BINDINGS */", glue).replace("WASM_BASE64", binary), encoding="utf-8")
print(out / "index.html")
