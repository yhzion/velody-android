"""Wire contract between the Velody phone app and the voice gateway.

Transport: one WebSocket per phone, ``ws://<host>:8121/v1/voice?token=<token>``.
The token is the content of ``~/.config/velody/gateway.token`` on the
workstation; the phone stores it in its settings. A phone whose address is in ``~/.config/velody/trusted-nets``
may leave it out (``access.py``); a request with an Origin, that is a web page, may not.

Binary messages carry audio, text messages carry one JSON object each.

Phone -> gateway
  binary   PCM16 little-endian, mono, 24 kHz microphone audio, any chunk size
           (the app sends 3200-sample chunks).
  hello    {"type":"hello","device":str,"app_version":str,"mode":Mode,
            "wake":bool,"location":Location|null,"aecho":bool,"navigation":true?,"navigating":bool?,"android_tasks":true?,"android_lookups":true?,"android_tools":true?}
           android_tasks: the phone can review Android task drafts on this connection; absent means unavailable.
           android_lookups: with android_tasks and an identified phone, accept read-only questions without opening another app.
           android_tools: with top-level welcome.android_tools true, the first identified hello with literal true enables opaque phone-tool decisions independently of android_tasks and android_lookups.
           navigation: the phone can follow a way (below); navigating: it still is
           aecho: the phone cancels Velody's own voice with its playback reference (the call
           audio mode's echo canceller fed by her voice track). Private readback always discards microphone input through its echo tail.

  android_lookup_done {"type":"android_lookup_done","id":str,"speak":true?}
           Close the matching lookup silently on this line. No facts or status. Only an opted-in answer may request speech.
  android_task_state {"type":"android_task_state","id":str,"state":"active"|"verified"|"reply"|"blocked"|"uncertain"|"cancelled"|"declined"}
           This socket's draft id, or a fresh id on a typed start. State only, never the goal, answer or connection details.
           "reason":"press" with "blocked" only, and only to a gateway whose welcome has the feature "android_task_press": the task
           stopped before a button that the owner presses himself.
  android_task_answer {"type":"android_task_answer","id":str,"text":str}
           Once within 10 s of an approved reply or an opted-in lookup completion on the same line, only with welcome.android_task_speech true.
           Nonblank, at most 300 UTF-16 units. Never for manual invitations or remote tasks.
  phone_request {"type":"phone_request","id":str,"authorization":"read"|"write"}
           Only after mutual negotiation and a verified local microphone final. A fresh opaque id requests an offer. No text or command. Never grants consent.
  phone_ready {"type":"phone_ready","id":str,"nonce":str,"authorization":"read"|"write"}
           Match the phone_offer on this socket. Reads have 120 seconds to complete. Writes require fresh approval within 30 seconds, then have 120 seconds to complete.
  phone_approval {"type":"phone_approval","id":str,"nonce":str,"authorization":"approved"|"declined"|"revoked"}
           approved and declined are valid only in Ready(Write). revoked is valid in Offered and Ready for both read and write; after Approved, revoked must not change state. approved is consumed once. No proposal, action or arguments.
  phone_completion {"type":"phone_completion","id":str,"nonce":str,"result":"verified"|"unverified"|"failed"|"denied"|"unavailable"|"ambiguous"|"cancelled"}
           After phone_ready for read, or phone_approval approved for write. Result status only; never the result value or private payload.

  set_mode {"type":"set_mode","mode":Mode,"reason":str,"aecho":bool}   aecho: for the mode asked for.
           reason "orb_hold" (tap): the phone is muted and he holds the screen to talk; the exchange stays open until ``release``.
           reason "mute" (tap): he has muted a continuous conversation; what is under way is finished, then it is idle
  release  {"type":"release"}                             he has let go of the screen: silence comes in the place of his voice, so that
           the conversation goes on to its answer. An exchange in which no words were recognised ends about a second later
  location {"type":"location","lat":float,"lon":float,"accuracy":float,"speed":float?,"heading":float?,"car":true?}   m/s, degrees from north;
           car: the phone is connected to a car, so that a way is gone by car
           {"type":"location","off":true} when location is no longer available
  navigation {"type":"navigation","on":false}             he has ended the way on the phone itself (the notification)
  say      {"type":"say","text":str}                      the boss touched words that speak for him; handled as if he said them
  aecho    {"type":"aecho","aecho":bool,"mic":str?,"output":str?,"car":true?}   whether the phone's conversation audio cancels Velody's own voice right now
           (its echo canceller attached for the session that just started, or not); sent whenever that changes.
           mic, output: the types of the microphone and the output in use ("builtin_mic", "bt_a2dp"), for the log
           car: her voice comes out of a car's loudspeakers: the canceller leaves some of it, so words that come and go with her own are dropped
  answer   {"type":"answer","id":str,"answer":str}         the boss touched a button of the question with that id; it is not speech.
           An answer that names a question already ended, or words that are not one of its buttons, is dropped
  music    {"type":"music","action":"pause"|"resume"|"previous"|"next"|"shuffle"|"repeat_one"|"stop"}
  playback {"type":"playback","track_id":str,"position_ms":int,"playing":bool,"remaining":int?,"next_id":str?,"playlist":str?}
           remaining is absent during repeat-one; only a playing phone with a low queue asks for more.
  video    {"type":"video","playing":bool}                a video with sound started or stopped; the conversation stays open and muted meanwhile
  models   {"type":"models"}
  set_model {"type":"set_model","slot":str,"id":str}      slot: the id of a role; the model is tried in that role before it is accepted
  connectors {"type":"connectors"}                       the services she reads for him, for the settings; what does not work is looked at again
  set_connector {"type":"set_connector","id":str,"name":str,"on":bool}   he has touched the switch of one thing that is read there
  connect  {"type":"connect","id":str}                     he wants to sign in to a service; answered with sign_in
  disconnect {"type":"disconnect","id":str}
  signed_in {"type":"signed_in","state":str,"code":str?,"error":str?,"error_description":str?}
           what the page has sent back to the phone, as it came. The code is a key: it is written nowhere

  ping     {"type":"ping","t":int}

Gateway -> phone
  binary   PCM16 little-endian, mono, 24 kHz assistant audio.
  welcome  {"type":"welcome","session":str,"server_version":str,"features":[str],"android_task_speech":true?,"android_tools":true?}
           Rust only: the optional private-synthesis flag requires confirmed local voice support. The optional android_tools boolean is a top-level capability, not a features entry; absent means no native phone-tool frames.
  mode     {"type":"mode","mode":Mode,"reason":str}       authoritative mode
  state    {"type":"state","state":State}
  assistant_text {"type":"assistant_text","delta":str}
  android_lookup {"type":"android_lookup","id":str,"text":str}
           Original spoken question on this phone, never an action. The lookup expires in ten seconds.
  android_task {"type":"android_task","id":str,"text":str,"action":"start"|"guide"|"cancel"}
           A draft for review, never an execution order. A local approval sheet can open over Velody on this phone.
           A fresh graphic ASCII id (1..64) for a start, the same id while active. Nonblank text up to 1600 UTF-16 units.
  android_task_speech_end {"type":"android_task_speech_end","id":str}
           Only on the submitting line, after the last audio frame or when the matching answer could not be spoken.
           The phone keeps casting off until playback drains or the line ends.
  phone_offer {"type":"phone_offer","id":str,"nonce":str,"authorization":"read"|"write"}
           Echo the phone_request id and mode with a fresh gateway nonce on this line only. Expire after 120 seconds without readiness. Never a proposal, action, argument, Intent, URI, class or shell command.

  user_text {"type":"user_text","text":str,"final":bool,"seq":int}  the same seq again corrects the words in place
  models   {"type":"models","items":[{"id":str,"name":str,"provider":str}],"roles":[{"id":str,"title":str,"about":str}],
            "current":{role id: model id},"error":str|null}  what each model may be chosen for, in this order; error: why the choice was refused
  connectors {"type":"connectors","items":[{"id":str,"name":str,"by":str,"about":str,"account":str,"state":"on"|"off"|"unknown","status":str,"note":str,
            "trouble":str,"read":str,"reads":[{"id":str,"title":str,"on":bool}],"connect":str,"disconnect":str,"again":str,"share":str}]}
            the answer to all of these but a connect that begins, and by itself when he has switched something by voice. It is worded for him: status in a
            word, note what he can do, trouble why what he has just done did not work, read when something was last read. reads are the switches of
            what is read by this way now. connect, disconnect and again (which sends connectors) are the labels of buttons, share a text to
            pass on; "" is none
  sign_in  {"type":"sign_in","id":str,"url":str}           the page to open in the browser of the phone, never inside the app
  music    {"type":"music","action":"offer"|"play"|"queue"|"stop","track":Track|null,"tracks":[Track]}
  question {"type":"question","id":str,"text":str,"buttons":[{"label":str,"answer":str}]}
                                                           a question waits for the boss (#86); the session is held meanwhile
  question {"type":"question","id":str,"done":true}       the question ended (answered, expired, stopped, replaced): clear it quietly
  error    {"type":"error","code":str,"message":str}
  pong     {"type":"pong","t":int}
  app_update {"type":"app_update","version":str}           phone fetches, verifies and installs the release
  navigation {"type":"navigation","on":bool}              he is on a way (``navigation.py``): the phone sends location about once a second, also
                                                           from the background, until on is false

Mode: "idle" (nothing streams; apps up to 1.1.6 listen for the wake call when wake is on),
      "tap" (one exchange; the gateway returns to idle after the answer and
             TAP_IDLE_SECONDS of silence, but never while he holds the screen),
      "continuous" (stays open until a stop phrase or set_mode).
State: "idle" | "listening" | "thinking" | "speaking".

The screen itself is written by the stage server (``stage_link.py``), never by this link.

Track:
  {"id":str,"title":str,"artist":str,"duration_ms":int,"url":str?,"thumbnail":str?,
   "lyrics":[{"t_ms":int,"text":str}]?,"path":str?,"playlist":str?,"radio":bool?}
  Queued tracks belong to the current playlist only; radio tracks follow the requested ones even in shuffle.
  ``url`` is an HTTP URL on the bridge (``/media/<id>``) once the audio is ready; ``path`` is
  the same file on the workstation, for the stage server.
"""

from __future__ import annotations

import json

SAMPLE_RATE = 24_000
GATEWAY_PORT = 8121
SERVER_VERSION = "1.2.85"
TAP_IDLE_SECONDS = 2.5
MODES = ("idle", "tap", "continuous")
STATES = ("idle", "listening", "thinking", "speaking")
FEATURES = ("wake", "stop_phrase", "stage", "music", "memory", "models", "question", "connectors", "android_task_press")
CONNECTING = ("connectors", "set_connector", "connect", "disconnect", "signed_in")  # what he does with them


class Pressed(str):
    """The answer of the button the boss touched, with the question it belongs to. It is the proof that he pressed, which words
    with the same text are not. ``PhoneSession`` alone makes one: in ``on_answer`` for a touch, and in ``on_user_text`` for
    ``consent.APPROVAL`` said aloud."""

    def __new__(cls, answer: str, question_id: str):
        pressed = super().__new__(cls, answer)
        pressed.question_id = question_id
        return pressed


def msg(kind: str, **fields) -> str:
    return json.dumps({"type": kind, **fields}, ensure_ascii=False)
