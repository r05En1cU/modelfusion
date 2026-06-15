#!/usr/bin/env python3
"""Direct vision smoke test for an OpenAI-compatible multimodal endpoint.

Confirms a provider/model can actually accept an image BEFORE we wire up the
ModelFusion Stage 0 multimodal routing (phase 2). This bypasses ModelFusion
entirely and talks to the API directly.

Pass everything on the command line (no env vars needed):

  python test-assets/vision_smoke_test.py test-assets/revenue-line-chart.png \
    --key sk-... --base-url https://api.minimaxi.com/v1 --model MiniMax-M3

Or fall back to env vars VISION_API_KEY / VISION_BASE_URL / VISION_MODEL.

Last resort: paste the key into KEY_FALLBACK below, then delete it after testing.

Requires: pip install requests
"""
import argparse
import base64
import json
import os
import sys

import requests

# Optional last-resort hardcode. Leave empty; delete any value after testing.
KEY_FALLBACK = ""


def main() -> int:
    parser = argparse.ArgumentParser(description="OpenAI-compatible vision smoke test")
    parser.add_argument("image", nargs="?", default="test-assets/revenue-line-chart.png")
    parser.add_argument("--key", default=os.environ.get("VISION_API_KEY") or KEY_FALLBACK)
    parser.add_argument(
        "--base-url",
        default=os.environ.get("VISION_BASE_URL", "https://api.minimaxi.com/v1"),
    )
    parser.add_argument("--model", default=os.environ.get("VISION_MODEL", "MiniMax-M3"))
    parser.add_argument(
        "--prompt",
        default="Describe this chart. What are the two lines, the trend, and roughly "
        "the start/end values of each?",
    )
    args = parser.parse_args()

    if not args.key:
        print("ERROR: provide the API key via --key, VISION_API_KEY, or KEY_FALLBACK.")
        return 2

    base_url = args.base_url.rstrip("/")
    with open(args.image, "rb") as f:
        b64 = base64.b64encode(f.read()).decode()
    data_url = f"data:image/png;base64,{b64}"

    payload = {
        "model": args.model,
        "messages": [
            {
                "role": "user",
                "content": [
                    {"type": "text", "text": args.prompt},
                    {"type": "image_url", "image_url": {"url": data_url}},
                ],
            }
        ],
        "max_tokens": 1024,
    }

    resp = requests.post(
        f"{base_url}/chat/completions",
        headers={"Authorization": f"Bearer {args.key}", "Content-Type": "application/json"},
        json=payload,
        timeout=120,
    )
    print("HTTP", resp.status_code)
    if not resp.ok:
        print(resp.text[:2000])
        return 1

    data = resp.json()
    try:
        print(data["choices"][0]["message"]["content"])
    except (KeyError, IndexError):
        print(json.dumps(data, indent=2, ensure_ascii=False)[:2000])
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
