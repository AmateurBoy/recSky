#!/usr/bin/env bash
# Phase 0 whisper.cpp matrix on this machine: Vulkan (RTX 3050 Ti) and CPU, four models, ru / en / mixed audio.
# Usage: spikes/whisper-bench/matrix.sh <audio-dir> <out-dir> [gpu|cpu|extra|all]
#   <audio-dir> holds ru-10min.wav, en-10min.wav, mixed-10min.wav (+ mixed-10min.blocks.json), 16 kHz mono.
# ggml lists Vulkan devices in driver order: here 0 is the integrated AMD Renoir, 1 the RTX 3050 Ti
# ($NV_DEVICE, $AMD_DEVICE override). Models come from $RECSKY_MODELS (default ~/.local/share/recsky/models). Each run writes <out>/<audio>__<label>.json
# and its log; a run whose JSON exists is skipped, so the script resumes.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
audio=$1; out=$2; what=${3:-all}
models=${RECSKY_MODELS:-$HOME/.local/share/recsky/models}
bin=$here/target/release/whisper-bench
vad=$models/ggml-silero-v5.1.2.bin
nv=${NV_DEVICE:-1}; amd=${AMD_DEVICE:-0}
mkdir -p "$out"
run() { # <audio> <label> <model-file> <args...>
  local a=$1 label=$2 model=$3; shift 3
  local json="$out/${a}__${label}.json"
  [ -f "$json" ] && return 0
  echo "== $a $label"
  "$bin" run --model "$models/$model" --audio "$audio/$a.wav" --vad-model "$vad" --label "$label" --out "$json" "$@" \
    2> "$out/${a}__${label}.log" || { echo "FAILED: see $out/${a}__${label}.log"; tail -5 "$out/${a}__${label}.log"; }
  tail -1 "$out/${a}__${label}.log"
}
declare -A M=([turbo-q8]=ggml-large-v3-turbo-q8_0.bin [turbo-q5]=ggml-large-v3-turbo-q5_0.bin [medium-q5]=ggml-medium-q5_0.bin [small]=ggml-small.bin)
if [[ $what == gpu || $what == all ]]; then
  for m in turbo-q8 turbo-q5 medium-q5 small; do
    run ru-10min "$m-gpu-full-fixed" "${M[$m]}" --backend gpu --gpu-device "$nv" --mode full --lang ru
    run en-10min "$m-gpu-full-fixed" "${M[$m]}" --backend gpu --gpu-device "$nv" --mode full --lang en
    run mixed-10min "$m-gpu-vad-auto" "${M[$m]}" --backend gpu --gpu-device "$nv" --mode vad --lang auto
  done
fi
if [[ $what == extra || $what == all ]]; then
  m=turbo-q5
  run ru-10min "$m-gpu-full-auto" "${M[$m]}" --backend gpu --gpu-device "$nv" --mode full --lang auto
  run ru-10min "$m-gpu-vad-auto" "${M[$m]}" --backend gpu --gpu-device "$nv" --mode vad --lang auto
  run en-10min "$m-gpu-vad-auto" "${M[$m]}" --backend gpu --gpu-device "$nv" --mode vad --lang auto
  run mixed-10min "$m-gpu-full-auto" "${M[$m]}" --backend gpu --gpu-device "$nv" --mode full --lang auto
  run mixed-10min "$m-gpu-vad-fixed-ru" "${M[$m]}" --backend gpu --gpu-device "$nv" --mode vad --lang ru
  run mixed-10min "$m-gpu-vad-auto-15s" "${M[$m]}" --backend gpu --gpu-device "$nv" --mode vad --lang auto --max-chunk 15
  run mixed-10min "$m-gpu-vad-auto-10s" "${M[$m]}" --backend gpu --gpu-device "$nv" --mode vad --lang auto --max-chunk 10
  run en-10min "$m-gpu-full-fixed-prompt" "${M[$m]}" --backend gpu --gpu-device "$nv" --mode full --lang en --prompt
  run ru-10min "$m-gpu-full-fixed-prompt" "${M[$m]}" --backend gpu --gpu-device "$nv" --mode full --lang ru --prompt
  run mixed-10min "$m-gpu-vad-auto-prompt" "${M[$m]}" --backend gpu --gpu-device "$nv" --mode vad --lang auto --prompt
  run en-10min "$m-gpu-vad-auto-prompt" "${M[$m]}" --backend gpu --gpu-device "$nv" --mode vad --lang auto --prompt
  run ru-10min "$m-gpu-full-fixed-beam5" "${M[$m]}" --backend gpu --gpu-device "$nv" --mode full --lang ru --beam 5
  run ru-10min "$m-gpu-full-fixed-noflash" "${M[$m]}" --backend gpu --gpu-device "$nv" --mode full --lang ru --flash-attn false
  run ru-10min "small-amd-full-fixed" "${M[small]}" --backend gpu --gpu-device "$amd" --mode full --lang ru
fi
if [[ $what == cpu || $what == all ]]; then
  for m in small medium-q5 turbo-q5; do
    run ru-10min "$m-cpu-full-fixed" "${M[$m]}" --backend cpu --mode full --lang ru
  done
fi
