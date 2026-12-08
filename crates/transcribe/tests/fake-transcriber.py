#!/usr/bin/env python3
"""A stand-in for recsky-transcriber in the job tests: same protocol, no whisper.

Every track gets chunks [0, 10), [10, 20), [20, 30) seconds; the microphone speaks Russian, other
tracks English. FAKE_MODE picks a failure:
  ok         finish normally;
  crash-gpu  on the GPU, die like a ggml abort after the first chunk;
  die        die after the first chunk this run produces, GPU or not;
  slow       sleep 5 s before every chunk (for cancelling).
Each job is appended as one JSON line to $FAKE_LOG.
"""
import json
import os
import sys
import time

if sys.argv[1:] == ["probe"]:
    print(json.dumps({
        "whisper": "fake",
        "gpuBuild": True,
        "gpus": [
            {"index": 0, "name": "Integrated", "integrated": True, "freeMib": 2000, "totalMib": 2048},
            {"index": 1, "name": "Fake GPU", "integrated": False, "freeMib": 4000, "totalMib": 4096},
        ],
        "preferredGpu": 1,
    }))
    sys.exit(0)

job = json.load(sys.stdin)
with open(os.environ["FAKE_LOG"], "a") as f:
    f.write(json.dumps(job) + "\n")
mode = os.environ.get("FAKE_MODE", "ok")


def emit(**e):
    print(json.dumps(e), flush=True)


emit(event="ready", backend="vulkan" if job["gpu"] else "cpu",
     device="Fake GPU" if job["gpu"] else "cpu",
     model=os.path.basename(job["model"]), whisper="fake", loadSec=0.1)
chunks_this_run = 0
for t in job["tracks"]:
    emit(event="track", file=t["file"], durationSec=30.0)
    mic = t["file"] == "microphone.wav"
    for start in (0.0, 10.0, 20.0):
        if start + 10.0 <= t["startSec"]:
            continue
        if mode == "slow":
            time.sleep(5)
        if chunks_this_run >= 1 and (mode == "die" or (mode == "crash-gpu" and job["gpu"])):
            sys.stderr.write("GGML_ASSERT: fake abort\n")
            os.abort()
        text = f"Фраза {int(start)}." if mic else f"Phrase {int(start)}."
        emit(event="chunk", file=t["file"], start=start, end=start + 10.0,
             lang="ru" if mic else "en", pRu=None, pEn=None,
             segments=[{"start": start + 1.0, "end": start + 4.0, "text": " " + text}])
        chunks_this_run += 1
        emit(event="progress", file=t["file"], sec=start + 10.0)
    emit(event="trackDone", file=t["file"])
emit(event="done")
