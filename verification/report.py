"""Exercise the generated standalone report in Chrome at two viewport sizes."""

import json
import subprocess
import sys
import tempfile
from pathlib import Path


def chrome(root, source, width, height, *args):
    command = [
        "google-chrome", "--headless", "--no-first-run", "--disable-gpu",
        "--disable-background-networking", "--hide-scrollbars",
        f"--user-data-dir={root / 'chrome'}", f"--window-size={width},{height}",
        *args, source.resolve().as_uri(),
    ]
    result = subprocess.run(command, capture_output=True, timeout=40)
    if result.returncode:
        raise RuntimeError(result.stderr.decode(errors="replace")[-1200:])
    return result.stdout.decode()


TEST = """
<script>
(() => {
  const $ = id => document.getElementById(id);
  const rows = () => document.querySelectorAll(".row");
  const status = mode => document.querySelector('[data-mode="' + mode + '"]').click();
  if (document.documentElement.scrollWidth > innerWidth) return;
  if (rows().length !== 6 || !$("count").textContent.includes("15")) return;
  if (!$("detail").textContent.includes("8 input files")) return;
  rows()[1].click();
  if (!$("detail").textContent.includes("6 input files")) return;
  $("filter").value = "us-east";
  $("filter").dispatchEvent(new Event("input"));
  if (rows().length !== 2) return;
  $("filter").value = "";
  status("deferred");
  if (rows().length !== 2 || !$("detail").textContent.includes("remaining budget")) return;
  status("skipped");
  if (rows().length !== 4 || !$("detail").textContent.includes("At or above target")) return;
  document.querySelector("summary").click();
  if (!document.querySelector("details").open) return;
  if (!$("download").href.startsWith("blob:")) return;
  document.body.setAttribute("data-browser-check", "passed");
})();
</script>
"""


def main(binary, output):
    output = Path(output)
    output.mkdir(exist_ok=True)
    args = [binary, "examples/events.jsonl", "--config", "examples/config.json"]
    expected = subprocess.check_output(args)
    report = output / "compact-report.html"
    subprocess.run([*args, "--html", "--out", report], check=True)
    html = report.read_text(encoding="utf-8")
    embedded = html.split('id="data">', 1)[1].split("</script>", 1)[0]
    assert json.loads(embedded) == json.loads(expected)
    (output / "compact-report.json").write_bytes(expected)
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        probe = root / "probe.html"
        probe.write_text(html.replace("</body>", TEST + "</body>"), encoding="utf-8")
        for width, height in [(1440, 900), (390, 844)]:
            dom = chrome(root, probe, width, height, "--dump-dom")
            assert 'data-browser-check="passed"' in dom, f"failed browser check at {width}px"
        screenshot = output / "preview.png"
        chrome(root, report, 1440, 900, f"--screenshot={screenshot.resolve()}")
        assert screenshot.read_bytes().startswith(b"\x89PNG\r\n")
    print("PREVIEW JSON equality, group selection, filtering, file details and both viewport checks passed")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
