"""Wire contract between the Velody phone app and the voice gateway.

Transport: one WebSocket per phone, ``ws://<host>:8121/v1/voice?token=<token>``.
The token is the content of ``~/.config/velody/gateway.token`` on the
workstation; the phone stores it in its settings.

Binary messages carry audio, text messages carry one JSON object each.

Phone -> gateway
  binary   PCM16 little-endian, mono, 24 kHz microphone audio, any chunk size
           (the app sends 3200-sample chunks).
  hello    {"type":"hello","device":str,"app_version":str,"mode":Mode,
            "wake":bool,"location":Location|null}
  set_mode {"type":"set_mode","mode":Mode,"reason":str}
  location {"type":"location","lat":float,"lon":float,"accuracy":float}
  card_action {"type":"card_action","card_id":str,"action":str,"value":any}
  music    {"type":"music","action":"pause"|"resume"|"next"|"stop"}
  playback {"type":"playback","track_id":str,"position_ms":int,"playing":bool}
  ping     {"type":"ping","t":int}

Gateway -> phone
  binary   PCM16 little-endian, mono, 24 kHz assistant audio (Haru frames).
  welcome  {"type":"welcome","session":str,"server_version":str,"features":[str]}
  mode     {"type":"mode","mode":Mode,"reason":str}       authoritative mode
  state    {"type":"state","state":State}
  assistant_text {"type":"assistant_text","delta":str}
  user_text {"type":"user_text","text":str,"final":bool}
  card     {"type":"card","card":Card}
  card_patch {"type":"card_patch","id":str,"ops":[CardOp]}
  scene    {"type":"scene","scene":Scene}
  music    {"type":"music","action":"offer"|"play"|"queue"|"stop","track":Track|null,"tracks":[Track]}
  error    {"type":"error","code":str,"message":str}
  pong     {"type":"pong","t":int}
  app_update {"type":"app_update","version":str}           phone fetches, verifies and installs the release

Mode: "idle" (nothing streams; wake listening when wake is on),
      "tap" (one exchange; the gateway returns to idle after the answer and
             TAP_IDLE_SECONDS of silence),
      "continuous" (stays open until a stop phrase or set_mode).
State: "idle" | "listening" | "thinking" | "speaking".

Card (A2UI-inspired declarative card, rendered natively and progressively):
  {"id":str,"kind":"briefing"|"list"|"chart"|"weather"|"music"|"approval"|"text",
   "title":str,"subtitle":str?,"accent":"#rrggbb"?,"blocks":[Block],"ttl_s":int?}
Block:
  {"type":"text","text":str,"size":"l"|"m"|"s"}
  {"type":"metric","label":str,"value":str,"unit":str?,"trend":"up"|"down"|"flat"?}
  {"type":"bar_chart","items":[{"label":str,"value":float}],"unit":str?}
  {"type":"line_chart","points":[{"x":str,"y":float}],"unit":str?}
  {"type":"list","items":[{"title":str,"subtitle":str?,"status":str?}]}
  {"type":"actions","actions":[{"id":str,"label":str,"style":"primary"|"secondary"}]}
  {"type":"progress","value":float,"label":str}
CardOp:
  {"op":"append_block","block":Block} | {"op":"set_block","index":int,"block":Block}
  {"op":"set","key":"title"|"subtitle"|"accent","value":str} | {"op":"remove"}

Scene:
  {"id":str,"theme":str,
   "palette":{"bg":["#rrggbb","#rrggbb"],"orb":["#rrggbb","#rrggbb","#rrggbb"],"text":"#rrggbb","accent":"#rrggbb"},
   "particles":{"kind":"none"|"snow"|"rain"|"storm"|"stars"|"confetti"|"leaves"|"fireflies",
                "density":float,"speed":float,"wind":float},
   "orb":{"shape":"sphere"|"blob"|"ribbon"|"swarm","energy":float},
   "typography":{"font":"sans"|"serif"|"rounded"|"mono","decoration":"none"|"santa_hat"|"glow"|"neon"},
   "ambient":{"lightning":bool,"vignette":float},
   "caption":str?}

Track:
  {"id":str,"title":str,"artist":str,"duration_ms":int,"url":str?,"thumbnail":str?,
   "lyrics":[{"t_ms":int,"text":str}]?}
  ``url`` is an HTTP URL on the gateway (``/media/<id>``) once the audio is ready.
"""

from __future__ import annotations

import json

SAMPLE_RATE = 24_000
GATEWAY_PORT = 8121
SERVER_VERSION = "1.0.0"
TAP_IDLE_SECONDS = 2.5
MODES = ("idle", "tap", "continuous")
STATES = ("idle", "listening", "thinking", "speaking")
FEATURES = ("haru", "wake", "stop_phrase", "cards", "scenes", "music", "memory")

CARD_KINDS = ("briefing", "list", "chart", "weather", "music", "approval", "text")
BLOCK_TYPES = ("text", "metric", "bar_chart", "line_chart", "list", "actions", "progress")
PARTICLES = ("none", "snow", "rain", "storm", "stars", "confetti", "leaves", "fireflies")


def msg(kind: str, **fields) -> str:
    return json.dumps({"type": kind, **fields}, ensure_ascii=False)


def validate_card(card: dict) -> list[str]:
    errors = []
    if not isinstance(card.get("id"), str) or not card["id"]:
        errors.append("card.id")
    if card.get("kind") not in CARD_KINDS:
        errors.append("card.kind")
    if not isinstance(card.get("title"), str):
        errors.append("card.title")
    for i, block in enumerate(card.get("blocks") or []):
        if not isinstance(block, dict) or block.get("type") not in BLOCK_TYPES:
            errors.append(f"card.blocks[{i}]")
    return errors


def validate_scene(scene: dict) -> list[str]:
    errors = []
    palette = scene.get("palette") or {}
    for key in ("bg", "orb"):
        if not isinstance(palette.get(key), list) or not palette.get(key):
            errors.append(f"scene.palette.{key}")
    particles = scene.get("particles") or {}
    if particles.get("kind") not in PARTICLES:
        errors.append("scene.particles.kind")
    for key in ("density", "speed"):
        value = particles.get(key)
        if not isinstance(value, (int, float)) or not 0 <= value <= 1:
            errors.append(f"scene.particles.{key}")
    return errors
