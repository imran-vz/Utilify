"""Render the site's share image with headless Chrome, from the site's own
fonts, icon and deck screenshot:

    python3 scripts/brand/cards.py

writes marketing/images/og.png (1200x630). Run it after gen.py or after
recapturing the deck screenshots (marketing/images/deck-*.webp).
"""

import subprocess
from pathlib import Path

SITE = Path(__file__).resolve().parents[2] / "marketing"
CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
W, H = 1200, 630

HTML = f"""<!doctype html><html><head><meta charset="utf-8"><style>
@font-face{{font-family:Geist;src:url(fonts/Geist-Regular.ttf);font-weight:400}}
@font-face{{font-family:Geist;src:url(fonts/Geist-Medium.ttf);font-weight:500}}
html,body{{margin:0;width:{W}px;height:{H}px;overflow:hidden;background:#0b0b0b;font-family:Geist;color:#f2f2f2}}
body{{position:relative;background-image:linear-gradient(#ffffff07 1px,transparent 1px),
  linear-gradient(90deg,#ffffff07 1px,transparent 1px);background-size:48px 48px}}
.glow{{position:absolute;inset:0;background:radial-gradient(55% 65% at 70% 45%,rgba(79,207,125,.09),transparent 70%)}}
.text{{position:absolute;left:64px;top:170px;width:400px;display:flex;flex-direction:column;gap:20px}}
.brand{{display:flex;align-items:center;gap:12px;font-weight:500;font-size:26px}}
.brand img{{width:34px;height:34px}}
h1{{margin:0;font-weight:500;font-size:58px;letter-spacing:-1.4px;line-height:1.06}}
p{{margin:0;color:#a8a8a8;font-size:22px;line-height:1.4}}
.deck{{position:absolute;left:500px;top:93px;width:666px;filter:drop-shadow(0 24px 48px rgba(0,0,0,.6))}}
.deck img{{display:block;width:100%}}
</style></head><body><div class="glow"></div>
<div class="text"><div class="brand"><img src="images/icon.webp">Utilify</div>
<h1>Your Mac, at a glance</h1>
<p>Open-source menu-bar utilities for macOS, written in Rust.</p></div>
<div class="deck"><img src="images/deck-home.webp"></div></body></html>"""

page = SITE / "_card.html"
page.write_text(HTML)
try:
    subprocess.run(
        [CHROME, "--headless=new", "--disable-gpu", "--hide-scrollbars", "--force-device-scale-factor=1",
         "--allow-file-access-from-files", f"--window-size={W},{H}",
         f"--screenshot={SITE / 'images' / 'og.png'}", f"file://{page}"],
        check=True, capture_output=True,
    )
finally:
    page.unlink()
print("wrote marketing/images/og.png")
