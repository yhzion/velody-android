# cast

The phone's screen and sound on their way to a computer in the room. The phone sends them to the stage, the stage hands them on to every receiver without opening or recording them. There are three ends: the **sender** (the app, `app/src/main/java/io/github/yhzion/velody/cast/`, or a tool beside it), the **stage** (`backend/stage/cast.py`, routed by `backend/stage/director.py` (`cast_link`)) and a **receiver**. The receiver is the presentation, which is not in this repository; nothing in this tree shows a cast. A big screen that only shows the same cues is another line (`stage-page`, `?watch=<device>` on `/ws`).

`lines.json` names the two ends outside the stage `client`. Both are updated by hand and therefore lag behind the stage, which a roll restarts.

## Who connects, with what pass

WebSocket `/cast` on the stage's port 8122.

| Address | Who | Which counts |
|---|---|---|
| `/cast?device=<name>` | the app | the newest app, while no tool sends |
| `/cast?device=<name>&tool=1` | a tool that stands in for the app | the newest tool |
| `/cast?watch=<name>` | a receiver | every one is given the cast; the newest says who hears |

`<name>` is the device name of the phone. With neither name the socket is closed with 1008 `whose?` (`backend/stage/director.py` (`cast_link`)). The first socket of a name makes the stage's session for that device.

The pass is the stage's usual one (`backend/stage/director.py` (`welcome`)): no token from this machine, none from the named phone (`backend/access.py`) calling the stage by its address, otherwise the gateway token as `?token=` or as the cookie `velody`. An `Origin`, when there is one, must match the host. Without a pass the upgrade is answered 403. The stage takes no compression on this path and no message above 4 MiB (`backend/stage/director.py` (`main`), `backend/stage/cast.py` (`server`)).

`GET /casting` answers `{"casting": true}` while some device has both a sender and a receiver (`backend/stage/cast.py` (`under_way`)). Only this machine may ask, without an `Origin`; `deploy/roll.py` (`casting`) asks before it restarts the stage. It is contracted in `casting.schema.json`.

## Messages

Texts are JSON; pictures and sound are binary frames. A text longer than 4096 characters is dropped by the relay, and so is a text whose `type` it does not hand on in that direction.

| Message | Direction | Sent by | Read by |
|---|---|---|---|
| `state` | sender-to-stage, stage-to-receiver | `Caster.sync`, `Caster.stop`; `Cast._switch` | the stage, the receiver |
| `quiet` | sender-to-stage, stage-to-receiver | `Caster.sync`, `Caster.route`, `Caster.stop`; `Cast._switch` | the stage, the receiver |
| `clock` | all four | the receiver asks with `id`; `Caster.order` answers with `id` and `at` | the sender, then the receivers |
| `hears` | receiver-to-stage, stage-to-sender | the receiver; `Cast.watch_side` | `CastCodec.parse`, `Caster.order` |
| `key` | receiver-to-stage, stage-to-sender | the receiver; `Cast._switch`, `Cast.watch_side` | `CastCodec.parse`, `Caster.order` |
| `wanted` | stage-to-sender | `Cast._tell_wanted` | `CastCodec.parse`, `Caster.order` |

The place that sends and reads each field stands beside it in the schema, under `$comment`.

- `wanted {on}`: whether this sender is to send. True while somebody receives and this is the sender that counts. Each sender is told when its value changes, and once when it connects. The app asks for the screen grant when it turns true (`Caster.requestIfNeeded`).
- `state {on}`: whether pictures are coming. The app says `on: false` when its own window is not the one shared for more than a fold, an unfold or a turn takes (`Policy.kt` (`Handoff`), 1.1 s). A receiver keeps the last picture during that time.
- `quiet {on, at}`: the phone has silenced itself because a receiver plays the sound, from `at` on the phone's clock.
- `hears {on, delayMs}`: the newest receiver plays the sound, `delayMs` behind. The phone leaves its own sound on again 3 s after the last `on: true`, so the receiver repeats it (`Policy.kt` (`SoundSide`)). After such a lapse it takes 5 s of repeats to silence the phone again.
- `key {}`: send the settings and a whole picture, and the sound settings before the next sound.
- `clock {id}` and `clock {id, at}`: the receiver asks, the phone answers with its clock in microseconds, so that the receiver can set the frame times beside its own.

## Binary frames

One WebSocket binary message is one frame. All numbers are big-endian.

| Bytes | Content |
|---|---|
| 0 | the kind: 1 video settings, 2 a whole picture, 3 what changed in a picture, 4 sound settings, 5 sound |
| 1 to 8 | the time, a signed 64-bit integer that is not negative |
| 9 to the end | the content of the kind |

There are no flags, no length field and no sequence number: the message is the frame, and the kind says whether a picture is whole. The time is the phone's monotonic clock in microseconds (`CastCodec.kt` (`nowUs`)), the same clock for pictures and sound and the one `quiet` and `clock` speak of. It starts at no particular value. Picture times only grow; sound times only grow within one capture. The settings of a kind carry the time of the frame they precede.

| Kind | Content, from byte 9 |
|---|---|
| 1 | Bytes 9 and 10: the width in pixels, 11 and 12: the height. Then, when the phone knows how it is held, the ASCII text `VD1:turn,inner,x,y,diameter;`. Then the H.264 SPS and PPS in Annex B (each behind a start code `00 00 01` or `00 00 00 01`). |
| 2 | One H.264 access unit in Annex B with an IDR slice (NAL type 5). |
| 3 | One H.264 access unit in Annex B without an IDR slice. There are no B pictures. |
| 4 | The AAC AudioSpecificConfig: `11 90`, AAC LC, 48 kHz, two channels. |
| 5 | One raw AAC frame of 1024 samples, without ADTS. |

The geometry text (`ScreenEncoder.kt`, `CastCodec.kt` (`videoConfig`), `Policy.kt` (`Geometry`)): `turn` is the display's rotation in quarter turns, 0 to 3; `inner` is 1 on a screen at least 600 dp wide (the unfolded one), else 0; `x` and `y` are the middle of the camera hole in ten-thousandths of the visible window; `diameter` is that of the hole in ten-thousandths of the window's short side, at most 1250. The last three are 0 when no hole is known. A decoder that does not know the text finds the first start code and passes over it. The width and height are the encoded size: even, the longer side at most 1600, lowered to 1280 when the phone cannot keep 58 pictures a second.

`frames.py` reads a frame, and `frames/` holds valid and refused examples of each kind (`tests/test_contracts.py` (`FramesTest`)). The other two checking tools know no such frames, so these are not under `examples/`.

### What a decoder may rely on

- A frame arrives whole, as the sender built it, and in the order in which the stage took it.
- The video settings come before the first whole picture of every new size, turn, screen or grant, and whenever somebody asked for a key frame. The periodic whole pictures, every 2 s, come without settings: the last ones stay good.
- When the app is refused a picture or settings (the window is not the shared one), it begins anew with settings and a whole picture (`Policy.kt` (`Pictures`)).

A decoder may **not** rely on a whole picture coming first: it drops parts until it has settings and a whole picture, and drops them again after `state {on: false}`. It may not rely on sound settings having come before the first sound it is given, though the relay sends the stored ones to whoever comes late. It may not rely on every time being later than the last: after a reconnection the stored whole picture comes again.

### Rate and size

The phone encodes at most 60 pictures a second at 5 Mbit/s constant bitrate, 3 Mbit/s when it falls behind, and AAC at 128 kbit/s, about 47 frames a second (`ScreenEncoder.kt`, `SoundCapture.kt`). When the socket holds 3 s of pictures it stops sending them until it holds under 0.2 s (`Policy.kt` (`Load`)); sound is dropped while 1,875,000 bytes wait. The stage limits no rate. It takes a message of at most 4 MiB, and hands on only frames of at least 9 bytes whose kind is 1 to 5.

## Late, gone, slow, key frames

**A receiver that comes late** is given, in this order, the last `state` and `quiet` as they were said, the last video settings, the last sound settings, and the last whole picture with all that followed it, pictures and sound. That tail is kept only while it is under 3,000,000 bytes; past that none is kept until the next whole picture, and a receiver that comes then may be given parts before any whole picture; only a first receiver makes the stage ask for a key frame.

**The first receiver** of a device makes the sender `wanted`, the page of the phone is told `watched`, and the sender is sent `key` when there is no tail.

**A receiver that falls behind**: each has a line of its own, so it holds back neither the others nor the phone. When more than 3,000,000 bytes of pictures and sound wait for it, all of them are dropped, sound too, and it gets nothing binary until the next settings or whole picture. Then it is given the video settings, the sound settings and that picture. Texts are not dropped: of `state` and `quiet` the newest waits, of `clock` the newest 16. The stage does not ask the sender for a key frame here; the next periodic one, at most 2 s away, serves.

**A receiver asks for a key frame** with `{"type": "key"}`: the stage hands it to the sender that counts, from any receiver.

**A receiver goes**: if it was the newest, the sender is told `hears {on: false, delayMs: 0}`. When the last one goes the sender is told `wanted {on: false}`, the tail is forgotten and pictures that still arrive are not kept; the settings are.

**The sender that counts changes or goes** (a tool comes or goes, the app goes): the receivers are told `state {on: false}` if the last `state` was on, and `quiet {on: false}` with the `at` of the last `quiet` if that was on; settings and tail are forgotten; parts are held back from each receiver until new settings or a whole picture. A new sender that counts while somebody receives is told `wanted` and then `key`.

**A second socket of the same kind** (the app again, the tool again) takes the place of the first at once. The old one is closed with 1000 `replaced`, or cut after 2 s. A sender that does not take a text for 3 s is cut.

**Keeping the line**: the app pings every 2 s and reconnects with a growing delay (`CastLink.kt`). The stage pings as the WebSocket library does, every 20 s.

## Differences between the ends

A difference is stated here, not repaired.

- `hears` and `clock` from a receiver are handed to the sender as they came, without a look at their other fields (`Cast._ask`); only the sender ignores what it does not know.
- The phone takes a `hears` without `delayMs`, or with one outside 0 to 10000, as one that names no delay (`CastCodec.parse`).
- The `at` of the `quiet` that the stage makes up when a sender goes is that of the last `quiet`, not the time now.
- The stage passes on a frame with a negative time; a receiver is not to take it.
- The stage looks only at the first byte and the length of a frame: it cannot keep a frame with a broken content from a receiver.

## Checks

`play/conversations/cast/` plays a sender and two receivers to the stage: one that is there first and one that comes late, one that falls behind, a phone that is unfolded and turned, a tool that takes over and a sender that goes (`play/README.md`). While the tests run, every text that `backend/stage/cast.py` queues for a receiver or sends to a sender is held to its schema, every binary frame it queues must have a sound head and be one that it was given, unchanged, and what `/casting` answers is held to `casting.schema.json` (`backend/tests/contract_watch.py`). No check in this tree sees what the app really sends: its texts are read from `CastCodec.kt` by name alone.
