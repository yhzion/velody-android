# Cuestream 1.0

A streaming protocol in which a model sends intent-shaped fragments, called cues, and a runtime performs them.

Status: first complete edition, 22 December 2026. The reference implementation is `backend/stage` in this repository. Where
it does not yet do what this text requires, [Annex A](#annex-a-state-of-the-reference-implementation) says so.

## Overview

Cuestream is a specification for streaming a scene from a language model in pieces called "cues". The display runtime performs each cue as soon as it arrives.

**Why we built it.** Card- and component-based approaches (A2UI, OpenUI, json-render) can use only components that developers have built in advance. They're safe and fast,
but they can't show anything outside that catalog. Generating an entire HTML page gives the model visual freedom, but the page takes a long time to finish and
doesn't flow into the next screen. Cuestream gives the model full control over the visuals while showing the first answer within seconds and keeping every transition seamless.

**Four principles guide the design.**

1. The sender expresses intent. The receiver enforces the physics. The model writes "이것을 여기에, 이 노래 줄이 시작될 때", and the runtime
   sizes the element to fit, shows it at the right time, and keeps it on screen.
2. Nothing breaks continuity. The same `id` always means the same thing. Each cue transforms into the next. Words move and shapes morph.
3. Facts come first. Draw only what the retrieved material supports. Never present an imagined picture as a view of the real thing.
4. The first piece is already an answer. The first visible cue alone must be enough to answer the question.

**How it works.** Each cue expresses one complete thought. The runtime draws it as soon as its closing tag arrives. A short initial stream sets the lighting, displays the answer, and
divides up the remaining space. Several "hands" then draw their assigned areas in parallel. Cues can carry timestamps so they appear in sync with a song's beat and lines of lyrics.
Answers to likely follow-up questions are prepared in advance so they can appear immediately.

**Measurements.** Across 8 recorded responses, the median time from when the data was ready to the first visible answer was 2.8 seconds. The median time to fill every area was 13.3 seconds, and the median time to completion was
26.0 seconds. Answers prepared in advance started immediately. These figures exclude retrieval time, which sometimes exceeded 20 seconds when a live web search was needed.

**Security.** The runtime treats model output as untrusted input. It strips scripts, external URLs, and event handler attributes, with the browser's Content Security Policy as a second
line of defense. We found seven ways around the first line of defense in the current implementation. Enabling the proposed policy blocked all seven. See Section 13 for details.

**When not to use it.** A2UI is a better fit for forms that require precise input, corporate design systems, OS-level accessibility, and interfaces shared by companies that don't trust one another.

![The evening weather forecast turns into outfit advice in 2.7 seconds](design/cuestream/transformation.webp)

*In 2.7 seconds, the weather screen turns into an answer to "저녁에 나가는데 뭐 입을까?" The model wrote both screens, and the runtime created the transition between them.*

---

## Contents

1. [Why](#1-why) · 2. [Principles](#2-principles) · 3. [Terms](#3-terms) · 4. [The cue](#4-the-cue) · 5. [Time](#5-time) ·
6. [Place, light and signals](#6-place-light-and-signals) · 7. [Materials, anchors and choices](#7-materials-anchors-and-choices) ·
8. [The chunk](#8-the-chunk) · 9. [Session, order and parallel hands](#9-session-order-and-parallel-hands) ·
10. [Continuity](#10-continuity) · 11. [Queue and prediction](#11-queue-and-prediction) · 12. [Performance to a clock](#12-performance-to-a-clock) ·
13. [Security](#13-security) · 14. [Degradation](#14-degradation) · 15. [Conformance](#15-conformance) ·
16. [Worked examples](#16-worked-examples) · 17. [Measurements](#17-measurements) ·
[Annex A](#annex-a-state-of-the-reference-implementation) · [Annex B](#annex-b-sources)

MUST, MUST NOT, SHOULD and MAY have the meaning of RFC 2119 and RFC 8174. Values called "reference" are what the reference
implementation uses. They are known to work and are not required.

## 1. Why

A spoken question deserves an answer that can be understood at a glance. The usual ways to let a model make a screen each give up
something that such an answer needs. This is their state in December 2026.

| Approach | What the model sends | Strong at | Cannot do |
|---|---|---|---|
| Cards. Velody 1.0 had 7 kinds of card and 7 kinds of block | Fields of a fixed form | Speed, predictability | Say anything the form did not foresee. Every answer looks like the last one |
| Declarative components: A2UI 1.0 [1], OpenUI Lang [6], json-render | A tree of components from an agreed catalogue, plus data | Native look, accessibility, forms, crossing trust boundaries, few tokens | Show what the catalogue lacks. A2UI sends "never raw HTML, CSS, or executable scripts" [2] and names the price itself: no arbitrary HTML in the app [3] |
| MCP Apps [4] | A reference to a predeclared `ui://` HTML resource, run in a sandboxed frame | Whole applications inside someone else's host | Be composed for this one question. The interface is written beforehand by a developer |
| A generated page: Google's Generative UI [5] | One complete HTML page | Freedom of form. Raters preferred it to Markdown in 82.8% of comparisons, ignoring generation time | Be quick. Its authors report that generation can often take a minute or two, that streaming cuts this by about half, and that code errors occasionally occur |

Three things are missing from all four, and they are what Cuestream is for.

- **Time.** None of them has a clock that sender and receiver share, so a fragment cannot say when it happens: on this beat, when this
  line is sung, after that thing has arrived. A generated page can only bring its own scripts and timers. The A2UI 1.0 specification does not mention transitions or animation and has no way to say when a component appears. An application can
  add both by itself.
- **Continuity.** They update a tree or replace a page. None defines what the old screen becomes. This matters beyond beauty: in a
  2026 study, animating the prompt into the response made participants 43% better at locating elements and 153% better at identifying
  changes [7].
- **A first fragment that already answers.** Declarative streams can reveal a layout progressively, and a page can render while it loads. Neither
  requires the first visible fragment to be the answer.

Use something else when the task is a precise form, when a company's design system must be matched exactly, when the platform's own
accessibility tree is essential, or when the sender is a third party. A2UI is made for those cases. Cuestream pays for its freedom
with more output tokens, with variation from run to run, and with a runtime that has to contain hostile markup.

## 2. Principles

1. **The sender states meaning; the receiver guarantees physics.** A cue says what a thing is, roughly where it belongs and when it
   happens. The receiver measures, fits, times, transforms and contains it. A sender never has to compute a pixel to be legible, and a
   receiver never invents content or style.
2. **Nothing cuts.** The screen is one continuous matter. Whatever appears grows out of something; whatever goes, dissolves or becomes
   something else.
3. **Truth first.** The sender uses only the facts it was given. Real things are shown through real material with its source. An imagined
   picture never stands in for how a real thing looks. What was not found is left out or said.
4. **The first thought is already the answer.** Whoever sees only the first visible cue has understood.
5. **No look is preset.** This protocol defines no widget, layout, chart or theme. A receiver MUST NOT restyle a cue except to keep it
   legible, inside its place and safe.
6. **Waiting is not decorated.** Neither side shows progress bars, spinners or loading text. What waits is alive: the creature moves to
   the place where the next part will appear.

## 3. Terms

- **Sender**: the model and the server that carries its words.
- **Receiver** or **stage**: the runtime that performs cues on a screen.
- **Cue**: one complete fragment, the unit of transport and of performance.
- **Stream**: the ordered cues of one model reply, or of several replies merged by the server.
- **Moment**: everything that belongs to one answer. A moment has one or more streams.
- **Hand**: one of several model replies that draw parts of the same moment at the same time.
- **Creature**: a living figure drawn by the receiver and directed by the sender. In this implementation it is Velody. Its operation
  is therefore named `velody`.
- **Material**: a photo, painted picture, video or 3D thing, referred to by key and never by address.

## 4. The cue

### 4.1 Grammar

ABNF as in RFC 5234; `%s` marks case-sensitive text (RFC 7405). Element and attribute names of the envelope are written in lower case.

```abnf
stream       = *( noise / cue )
noise        = 1*any             ; anything that does not start a cue; ignored
cue          = "<cue" *( ws attribute ) [ ws ] ">" content "</cue>"
             / "<cue" *( ws attribute ) [ ws ] "/>"      ; empty content
attribute    = attr-name [ ws ] "=" [ ws ] ( DQUOTE *dq-char DQUOTE / "'" *sq-char "'" )
attr-name    = 1*( ALPHA / "-" )
content      = *any              ; HTML and SVG; ends at the first "</cue>"

name         = ( ALPHA / "_" ) *( ALPHA / DIGIT / "_" / "-" / "." )
number       = 1*DIGIT [ "." 1*DIGIT ] / "." 1*DIGIT
signed       = [ "+" / "-" ] number
index        = 1*DIGIT
gap          = 1*SP

op           = %s"add" / %s"scene" / %s"patch" / %s"remove" / %s"velody" / %s"next" / %s"hand"
layer        = %s"back" / %s"art" / %s"info" / %s"text" / %s"front"
place        = %s"full" / number 3( gap number )          ; x y w h
align        = edge [ gap edge ]                            ; horizontal vertical
edge         = %s"start" / %s"center" / %s"end"
fit          = %s"contain" / %s"none"
split        = %s"words" / %s"chars"
line         = index
duration     = number %s"s"

time         = %s"now" / "+" duration / anchor [ offset ]
anchor       = %s"t:" number / %s"beat:" index / %s"bar:" index / %s"section:" index
             / %s"line:" index / %s"after:" [ name "/" ] name
offset       = ( "+" / "-" ) duration

palette      = color *( gap color )
color        = "#" ( 8HEXDIG / 6HEXDIG / 3*4HEXDIG )
unit         = number                                      ; 0 to 1: camera, shape
mood         = %s"calm" / %s"happy" / %s"focus" / %s"listen" / %s"think" / %s"talk"
             / %s"dance" / %s"sleepy" / %s"surprise"
point        = signed 2( gap signed )                       ; x y z of an anchor in 3D
key          = 1*( ALPHA / DIGIT / "_" / "-" / "." )     ; of a material

any          = %x09 / %x0A / %x0D / %x20-D7FF / %xE000-10FFFF
dq-char      = %x09 / %x0A / %x0D / %x20-21 / %x23-D7FF / %xE000-10FFFF
sq-char      = %x09 / %x0A / %x0D / %x20-26 / %x28-D7FF / %xE000-10FFFF
ws           = 1*( SP / HTAB / CR / LF )
```

Rules the grammar cannot express:

- `<cue` starts a cue only when the next character cannot continue a name. A `>` inside a quoted value does not end the tag.
- Cues do not nest. The first `</cue>` ends the cue, so content cannot contain that text.
- Text outside cues, such as a model thinking aloud, is ignored. An unfinished cue at the end of a stream is dropped.
- In a time expression a trailing sign, number and `s` is always the offset. A name that is used with `after:` therefore MUST NOT end
  like one, as in `part-2s`.
- An attribute value outside its grammar counts as absent, and the default applies. The rest of the cue is still performed.
- An unknown `op` is ignored together with its cue. An unknown attribute is ignored.

### 4.2 Attributes

| Attribute | Applies to | Default | Meaning |
|---|---|---|---|
| `id` | all | required | The identity of the thing. See chapter 10. A cue without it is dropped |
| `op` | all | `add` | What the cue does, 4.3 |
| `layer` | add | `info` | Depth, from back to front: `back`, `art`, `info`, the creature, `text`, `front` |
| `place` | add, patch, velody, hand | `full` | The box the content is fitted into, 6.1 |
| `align` | add, patch | `center center` | Where content smaller than its place stands |
| `fit` | add, patch | `contain` | `contain` scales the content into its place. `none` leaves its size alone |
| `at` | all except next, hand | `now` | When the cue is performed, chapter 5 |
| `until` | add, patch | none | When it leaves. A cue with `line` leaves at the next line |
| `out` | add | `0.35s` | How long leaving takes |
| `split` | add | none | Wraps every word or character in `<span class="u">`, chapter 12 |
| `line` | add | none | The cue performs this line of the song or speech |
| `palette` | scene, velody | unchanged | Up to five colours for a scene, three for the creature |
| `ink`, `bg`, `camera`, `fonts` | scene | unchanged | 6.2 |
| `mood`, `shape`, `parent` | velody | unchanged | 4.4 |
| `key`, `ask` | next | required | 11.2 |

### 4.3 Operations

| `op` | Effect |
|---|---|
| `add` | Performs the content. If a thing with this identity exists, that thing becomes this one |
| `scene` | Sets the light of the whole stage. Its `<style>` applies to all cues. Any other content is background art |
| `patch` | Changes `place`, `fit`, `align` or `until` of an existing cue, and its content if the patch has any |
| `remove` | Lets a thing leave. A child of the creature flies home and merges |
| `velody` | Directs the creature |
| `next` | Names something the person will probably say next. Nothing is drawn by the cue itself |
| `hand` | Reserves a place and briefs another hand to draw it, 9.3. The content is a sentence for a model, never shown |

### 4.4 The creature

The receiver owns the identity of the creature: a luminous liquid body with a small face that breathes, blinks and reacts to voice and
beat. The sender owns its part in the answer: `place`, `palette`, `mood`, `shape` (0 smooth, 1 very liquid) and content. The content is
worn, held or grown, and is drawn in `viewBox="-100 -100 200 200"`, where radius 60 is the skin.

The body is centred in its place. The reference radius is 0.62 of half the shorter side, so that worn things still fit. A cue with
`parent` creates a child that buds off the parent.

### 4.5 Content

Content is HTML and SVG with optional `<style>`. CSS animation, transitions, 3D transforms, masks, blend modes, SVG filters and SMIL are
available. Chapter 13 lists what is removed.

- **Scope.** Everything in a cue is local to it: class names, `@keyframes` names and the `id` values of elements. The receiver MUST keep
  two cues that both define a gradient `id="g"` apart. `:scope`, `:root` and `#<id of the cue>` all address the cue's own root.
- **Reserved names.** The receiver adds the classes `u`, `on`, `is-in`, `is-out` and `is-now`. Any other class or attribute the receiver
  uses for itself MUST be unable to collide with the sender's names.
- **State.** The root has `.is-in` while the cue is present, `.is-out` while it leaves, and `.is-now` while its line is performed.
- **Entrance.** If the sender wrote a finite entrance animation, the receiver uses it. If not, the receiver gives a soft one.
- **Type.** Sizes are in `em`. The receiver chooses the size of one `em`, 6.1.
- **Artwork.** A single `<svg>` or a single material alone in a cue is artwork. It fills its place and is not fitted as text.
- **Fonts** are named by family from a list the sender was given. An unknown family falls back to the receiver's default.

## 5. Time

| Expression | The cue is due |
|---|---|
| `now` | On arrival |
| `+1.2s` | 1.2 s after its stream began |
| `after:title+0.4s` | 0.4 s after the cue `title` of the same stream was performed. `other/title` names another stream |
| `t:63.5` | At 63.5 s of the clock |
| `beat:32`, `bar:8`, `section:2`, `line:5` | At that beat, first beat of that bar, section or line. All count from 0 |
| `line:5-0.15s` | 0.15 s before line 5 |

The clock is the position of the media while a song is performed, and otherwise the seconds since the moment began.

- A cue that is not due waits. A cue that names something unknown waits until it is known, and waiting never blocks another cue.
- A cue that arrives late is performed at once, unless its `until` has passed as well. Then it is dropped. For a cue with `line` and no
  `until`, the start of the next line counts as `until`. A lyric is never shown after it was sung.
- A late cue MUST NOT replace a thing with the same identity whose due time is later than its own.
- When the clock is moved, by a seek or by a pause, everything follows the new position.

## 6. Place, light and signals

### 6.1 Place

`place="x y w h"` is a box in fractions of the **safe area**, the part of the screen that no system element covers. `full` means the whole
screen to its edges for `back` and `art`, and the whole safe area for the other layers. So `full` and `0 0 1 1` differ for a background.

- The receiver clips the box to the safe area and MUST keep its size above zero. The reference minimum is 0.02.
- With `fit="contain"` the receiver finds the largest size of one `em` at which the content fits the box. The reference searches from
  6 px to 1.2 times the height of the box, at most 320 px.
- Content that moves out of the screen by its own animation, on any layer except `back` and artwork, is shifted and scaled back in.
- When the screen changes, because a phone is unfolded or rotated, every place is computed again and things travel to their new places.

Two cues of different hands SHOULD NOT share a place. The opening that hands out the places is responsible for this.

### 6.2 Light

| Attribute of `scene` | Meaning |
|---|---|
| `palette` | Becomes `--c1` to `--c5` |
| `ink` | The colour of words on this light, `--ink` |
| `bg` | A CSS background. Addresses are not allowed in it |
| `camera` | 0 to 1: how strongly the frame moves with the beat |
| `fonts` | Families to load early, separated by commas |

A scene may be sent again at any time, also with `at`. The old light always blends into the new one. The reference takes 1.4 s.

### 6.3 Live signals

The receiver writes these CSS custom properties on the stage in every frame. A fragment comes alive by using them in `calc()`, without
any script.

| Property | Range | Meaning |
|---|---|---|
| `--t` | s | The clock |
| `--beat`, `--section`, `--line` | integer | Present beat, section and line |
| `--phase`, `--bar`, `--line-p` | 0 to 1 | Progress within the beat, the bar and the line |
| `--pulse`, `--down`, `--hit` | 1 falling to 0 | Struck on each beat, on the first beat of a bar, and at the start of a section |
| `--energy`, `--bass`, `--mid`, `--high`, `--onset` | 0 to 1.5 | Loudness and bands of the music, normalised to the 98th percentile |
| `--voice`, `--mic` | 0 to 1 | Level of the assistant's and of the person's voice |
| `--c1` to `--c5`, `--ink` | colour | From the scene |
| `--age`, `--life` | s, 0 to 1 | On the cue: seconds since it appeared, and progress from `at` to `until` |
| `--i`, `--n`, `--at` | integer, integer, s | On a split unit: its number, the count, and when it is voiced, counted from the start of its line |

The pulses decay exponentially. The reference rates are 6, 3.5 and 3 per second for `--pulse`, `--down` and `--hit`.

## 7. Materials, anchors and choices

### 7.1 Showing what exists

```html
<figure data-material="key"></figure>
```

The sender receives keys together with the facts. Every material has `kind`, `of` (what it shows) and `source`. The figure says where the
thing is; the receiver puts the thing there.

| Kind | Key in the reference | Behaviour |
|---|---|---|
| Photo | `<hash>.jpg` and others | Keeps its proportions; can be masked, clipped and moved |
| Painted picture | `pic-<hash>.webp` | Covers its place |
| Video | `yt-<id>` | One plays, with its own controls, in a 16:9 box. Others are stills that start when touched |
| 3D thing, a "solid" | `3d-<hash>.glb` | Its poster `3d-<hash>.png` stands there first; then it takes shape and turns under the finger. It comes from a public library or is made from one picture of the thing; then `asset.extras.pose` of the file says from where that was taken |

Videos and solids are **lasting objects**. A cue only says where they are. When cues change around it, a video keeps playing and a solid
keeps its pose while it travels to the new place.

A material may still be in the making. The receiver asks for it at once, the server holds the request until the file exists, and the
thing arrives softly when it is ready. The rest of the cue does not wait.

### 7.2 Asking for something new

| Attribute on `<figure>` | Meaning |
|---|---|
| `data-picture="..."` | Paint this. The description is in English: subject, style, light, composition, no lettering |
| `data-shape="tall"`, `wide` or `square` | Its proportions. The default is `tall` |

The server replaces the request by `data-material` before the cue reaches the receiver. The key is
derived from the request, so the same request never costs twice.

A painted picture is imagination. It MUST NOT be used to show how a real person, place or product looks.

### 7.3 Anchors in 3D

Inside the figure of a solid, a label can point at a part:

```html
<figure data-material="3d-0f3c.glb">
  <span data-at="0 0.8 0.3">머리</span>
  <span data-at="-0.6 0 0.2">꼬리</span>
</figure>
```

`data-at` is a `point`. The origin is the centre of the thing's bounding box, and 1 is the distance to its farthest vertex, so the thing
fills a ball of radius 1. `x` points right, `y` up and `z` towards the viewer in the first pose.

The receiver keeps the label at the projected point while the thing turns, travels and grows. It lets the label fade while its part is
behind the thing, and keeps labels on the screen and apart from each other. Until the solid is ready, labels SHOULD stay hidden, because
the poster does not know where the parts are.

### 7.4 Choices and touch

```html
<button data-say="첫 번째로 할게">첫 번째</button>
```

Touching it says these words for the person, exactly as if they had been spoken. It is the only interactive element. There are no forms,
links or handlers.

- The touch target MUST be at least 44 by 44 CSS pixels, and the button MUST react visibly at once.
- Only a real touch may trigger it, never a script, an animation or the end of a timer.
- The words behind a button come from the model. A receiver treats them as speech and nothing more. Whatever acts on speech keeps its own
  confirmation for consequences such as sending, deleting, buying or approving.
- When the application supplies choices as `{label, say}`, the sender MUST show every one of them with exactly its `say`.

## 8. The chunk

Streaming protocols choose a unit. Tokens are too small: half a sentence flickers, and half a tag cannot be drawn. A page is too large:
nobody waits half a minute for a glance. The unit here is **one complete thought**: a fragment that can be drawn alone and means something
alone.

- A cue is final when `</cue>` arrives. The receiver performs it then, never before, and never has to repair half-open markup.
- A failed cue costs one thought. The stream goes on.
- Sending the same cue twice changes nothing visible, so repeating after a lost connection is safe.

Every character before the closing tag is time the person waits. This gives the sizes:

| Cue | Target | Reason |
|---|---|---|
| The whole opening | under 1,500 characters | Light, answer and places are up within seconds |
| First version of a part | under 700 characters | Complete in its essential form |
| Second, richer version, same `id` | about 2,000 to 4,000 characters | The person is already looking at the first; it grows |
| One line of a song | under 1,100 characters | It has a deadline |
| Any cue | under 6 KB | Larger thoughts are two thoughts |

A server MUST refuse cues above a fixed limit. The reference limit is 24,000 characters.

**Essential, then rich.** A hand sends its part small and complete, then once more with the same `id` and more depth. Because identity
means transformation, the second does not replace the first. It grows out of it.

## 9. Session, order and parallel hands

### 9.1 Messages

One JSON object per message over an ordered, reliable connection. The reference uses a WebSocket at `/ws`.

| Direction | Message | Meaning |
|---|---|---|
| stage to server | `{"type":"hello","version":"cuestream/1","w","h","safe":{"x","y","w","h"},"dpr","have":{stream:seq},"moment":int,"seen":bool}` | First message. Sizes in CSS pixels. `have` and `moment` say what it still shows after a lost connection |
| stage to server | `{"type":"signal","seen":bool}` | Whether somebody can see the stage. Nothing is prepared for one that nobody sees |
| stage to server | `{"type":"open","ask":str}` | A request |
| stage to server | `{"type":"open","key":str,"ask":str}` | A predicted request, 11.2. `ask` is used when nothing is prepared |
| server to stage | `{"type":"say","text":str}` | The request in the person's words, shown briefly |
| server to stage | `{"type":"moment","id":int}` | A new moment begins: what is on screen becomes the past, chapter 10 |
| server to stage | `{"type":"data","key":str,"value":any}` | Timing data that cues refer to, 12.1 |
| server to stage | `{"type":"stream","id":str,"state":str}` | Life of a stream: `start`, then `end` or `error`. It may carry `model` for diagnosis |
| server to stage | `{"type":"cue","stream":str,"seq":int,"xml":str}` | One cue as text |
| server to stage | `{"type":"play"}` | Starts the clock of the moment, and its media if it has any |

A server that starts a moment by itself MUST send `moment` before its first cue. A stage MAY act as if it had received one when it sends
`open`. Receiving it twice has no further effect. Unknown types are ignored.

How a phone application, a voice service and the stage server talk to each other is the business of the product. For Velody it is defined
in [cuestream-contract.md](cuestream-contract.md). There, a request reaches the stage server as `show`, more facts as `facts`, and a song
as `perform`.

### 9.2 Order

- Within one stream, cues that are due at the same time are performed in order of arrival. `seq` serves diagnosis and is not needed for
  ordering.
- Between streams nothing is guaranteed. A cue MUST NOT depend on a cue of another stream, except through `after:stream/name`, which waits.
- Identities are local to a stream. Two streams that both send `id="chart"` in the same moment mean two things. A server that wants
  several replies to share identities merges them into one stream, as 9.3 does.

### 9.3 Hands

A single reply is written in sequence, so the last part of a picture waits for all others. Several replies at the same time remove that
wait, if somebody first decides what belongs where.

```mermaid
sequenceDiagram
  participant P as Person
  participant S as Server
  participant O as Opening
  participant H as Hands, 2 to 4
  participant T as Stage
  P->>S: question
  S->>S: look up the facts
  S->>O: question, facts, what is on screen
  O-->>T: scene (light)
  O-->>T: lead (the answer)
  O-->>S: hand "sky", brief and place
  S->>H: sky: brief, place, light, answer
  O-->>S: hand "hours", brief and place
  S->>H: hours: brief, place, light, answer
  O-->>T: next, next
  H-->>T: hours, essential
  H-->>T: sky, essential
  H-->>T: sky, richer
  H-->>T: hours, richer
```

1. The **opening** is one short reply: a `scene`, the `lead` with the answer itself, two to four `hand` cues and the `next` cues.
2. The server starts a reply for each hand the moment its cue closes, without waiting for the end of the opening. The hand gets the
   question, the same facts, the cues already on screen, its place and its brief.
3. A hand draws only its own place and its own `id`. `scene`, `next` and `hand` from a hand are discarded.
4. The server merges everything into one stream. The `hand` cue itself also goes to the stage, so that the creature can visit the places
   that are still empty and the waiting looks intended.
5. The stream ends when the last hand has finished.

Separate questions asked close together are separate streams with a room of their own on the shared screen. Each is carried by a child of
the creature, which buds off, brings its answer and merges back.

## 10. Continuity

**Identity.** The `id` is the meaning of a thing, not its position or its shape. The temperature is the same thing when it moves from
today's screen to tomorrow's. A sender is told what is on the screen, with ids, and reuses an id exactly when the meaning is the same.

**A new moment** turns everything on screen into the past. The past stays visible and alive until the new moment has grown out of it.

When a cue is performed, the receiver looks for the thing it grows out of:

1. the thing with the same identity in this moment;
2. otherwise the thing of the past with the same `id`, whatever stream it came from;
3. otherwise the nearest thing of the past of the same kind, words for words and artwork for artwork, judged by distance and size;
4. otherwise nothing: it enters by itself.

Then one becomes the other:

| From and to | Transformation |
|---|---|
| Words to words | A word that both contain travels to its new place, size and colour. Other old words dissolve, other new words arrive one after another |
| Shapes to shapes | Outlines are matched by position, size and paint, and flow into each other. The exact new shape takes over while both still move together |
| Same material in both | It is one object and travels |
| Words to artwork or the reverse | The new thing grows out of the box of the old one while that one dissolves |
| Light to light | Colours and background blend |
| Creature | One body, always. It moves, changes its colours and mood, and changes what it wears |

**What is left.** Old words dissolve when the first new words arrive, so that two texts never compete. Old artwork steps back in brightness
when the new light arrives. Whatever the new moment has not used by the end of its stream dissolves. A receiver MUST NOT clear the screen
at any point, and MUST NOT show an empty stage between two moments.

Reference timing: 900 ms for a transformation with `cubic-bezier(.45,.05,.15,1)`, 620 ms for an arriving word, 360 to 420 ms for
dissolving words, 900 ms for what is left over, starting 600 ms after the end of the stream.

**During a transformation** the entrance animation of the new cue is skipped, because the transformation is its entrance.

## 11. Queue and prediction

### 11.1 Queue

The receiver keeps one queue for all streams. In every frame it performs what is due. A sender can therefore write far ahead of the clock
and in any order: the fifth line of a song may arrive before the second.

### 11.2 Prediction

At the end of an opening the sender names what the person will probably say next:

```html
<cue op="next" id="n1" key="weather.night_return" ask="밤 11시쯤 들어올 땐 얼마나 추워?"></cue>
```

- `ask` is in the person's own words. `key` identifies the subject.
- The server looks up the facts and writes the answer in the background, at lower priority than anything the person is waiting for.
- The stage may offer `ask` as something to touch. When it is chosen, the server sends the prepared cues at once and goes on streaming what
  is not finished yet.
- A prepared answer MUST be discarded when its facts are out of date. "Now" does not keep for an hour.
- Prediction is only a matter of speed. An answer that was not prepared is made as usual.

## 12. Performance to a clock

### 12.1 Timing data

For a song the server sends one `data` message with the key `music` before the first cue:

```json
{"title": "우산 아래 작은 불빛", "artist": "벨로디", "tempo": 95.7, "duration": 132.36, "url": "songs/.../song.m4a",
 "beats": {"tempo": 95.7, "beats": [0.0, 0.6], "downbeatPhase": 1, "sections": [0.0, 24.8, 34.76], "duration": 132.36,
           "fps": 30, "energy": [], "bass": [], "mid": [], "high": [], "onset": [], "rms": []},
 "lyrics": [{"t": 0.0, "text": "유리문 밖엔 비가 내리고"}, {"t": 5.0, "text": "접힌 우산을 천천히 펴"}]}
```

All times are seconds. `beats` holds the time of each beat, and `downbeatPhase` is the number of the first beat that starts a bar of four.
The envelopes are sampled `fps` times a second. (The arrays are shortened here.)

### 12.2 The clock

The clock is the media itself. If another program plays the media, that program reports its position and the receiver interpolates between
reports. There is never a second player and never a free-running timer beside the music.

### 12.3 Lines and units

A cue with `line="5" at="line:5-0.15s" split="chars"` stages line 5. The receiver wraps each unit in `<span class="u">` with `--i` and `--n`,
gives it `--at`, and adds the class `on` when it is voiced. The sender decides what "voiced" looks like.

If only the start of each line is known, the receiver spreads the units over the line by their length and pulls each to a beat that is
closer than 0.13 s. If the time of each word is known, it MUST use those times.

### 12.4 Writing ahead

Lines and backdrops are separate replies, written at the same time in the order they will be needed, in the light set by one opening. Music
starts when the first two lines are ready, or after 20 s at the latest. Neighbouring lines are told each other's words so that they differ.

### 12.5 Speech

The same mechanism fits speech: sentences are lines, and `--voice` carries the level. Timing data for speech has the same form without
`beats`. The reference does not send it yet.

## 13. Security

The model is not an adversary, but its input can be. A web page that was looked up can contain instructions, and the model may follow them.
**Every cue is therefore untrusted input**, whoever wrote the prompt. The danger is threefold: code running in a page that holds an access
token, a request to a foreign address that carries data away, and words put into the person's mouth.

### 13.1 First wall: remove

The receiver parses a cue into an inert document, removes what is listed here, and only then attaches it.

| Removed | Why |
|---|---|
| `script`, `iframe`, `object`, `embed`, `foreignObject`, `link`, `meta`, `base`, `canvas` | Run code, load documents or change the page |
| `form`, `input`, `textarea`, `select`; `button` without `data-say` | Collect or send data |
| `img`, `video`, `audio` | Load from an address. Materials are named by key instead |
| Every attribute starting with `on` | Runs code |
| `href`, `xlink:href` and `src` unless they start with `#` | Leave the fragment |
| Every CSS value that can load something from outside the fragment: `url()`, `image-set()`, `src()`, `@import`, `@font-face` | A request carries data away |
| SMIL elements whose `attributeName` is `href`, `xlink:href`, `src` or starts with `on` | They write after the check what the check removed |

An allow-list of elements, attributes and CSS functions is RECOMMENDED over this deny-list. Check CSS after the CSS parser has read it,
including nested rules, keyframes and `style` attributes. Text patterns miss escapes such as `\75rl(`.

Cues are also confined in space: they live inside the stage, cannot cover the receiver's own controls, and receive no touch except on
`data-say`, videos and solids. `data-material` accepts only a `key`, never a path.

### 13.2 Second wall: forbid

A sanitiser has gaps, as the reference shows. The page MUST therefore also be served with a policy under which a missed fragment is
harmless. This one lets the reference work fully:

```
Content-Security-Policy: default-src 'none'; script-src 'self' 'sha256-<hash of the import map>' 'wasm-unsafe-eval';
  style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; media-src 'self'; font-src 'self';
  connect-src 'self' data: blob:; worker-src blob:; frame-src https://www.youtube.com; base-uri 'none'; form-action 'none'
```

`style-src 'unsafe-inline'` is necessary, because cues bring styles. `script-src` MUST NOT contain `'unsafe-inline'`.

### 13.3 What was found

Twenty hostile fragments were performed by the reference stage in Chromium, each on a fresh page.

| Result | Fragments |
|---|---|
| Stopped by the first wall, 13 | `script`; an event attribute; `img`; `iframe`; `foreignObject`; `<image href>`; `@import`; `@font-face`; `url()` in a rule, in a variable, in a media query and in a `style` attribute; `image-set()` in a rule |
| Reached a foreign address, 6 | `url()` inside `@keyframes`; `url()` in a nested CSS rule; `\75rl()` in a `style` attribute; `image-set()` in a `style` attribute; `image-set()` in the `bg` of a scene; SMIL `<set attributeName="href">` on an SVG image |
| Ran code after a touch, 1 | SMIL that animates the `href` of an SVG link to `java&#9;script:` |

With the policy of 13.2 all seven were stopped, while pictures, films, a 3D thing, the video frame and the WebSocket kept working.

### 13.4 Truth as a safety property

Facts reach the sender with their source and time. What was not found is listed as `not_found`, so that a gap is known to be one. A
wrong number in beautiful type is worse than no screen.

## 14. Degradation

| When | Then |
|---|---|
| The model is slow | The first complete thoughts are on screen. The creature visits the empty places |
| A hand fails or never answers | Its place stays empty. The answer is complete without it, because the lead carries it |
| A cue is broken, too large or forbidden | That cue is lost. The stream goes on |
| Two hands overlap | A server SHOULD give the later one the free part of its place |
| A picture or 3D thing is late | It arrives softly later. A solid takes shape out of its poster |
| A picture or 3D thing fails | The figure is removed; a solid leaves its poster |
| A video may not be played here | Its still remains. A touch opens it where it can be played |
| No 3D graphics | The poster remains |
| A font is missing | The default family; places are fitted again when a font arrives |
| Beats or lyrics are unknown | Signals rest at 0. Cues tied to them wait and are not shown at a wrong time |
| The connection is lost | The screen stays as it is and continues to live. The stage connects again and introduces itself |
| The person prefers reduced motion | Transformations become short blends; pulses and camera rest |
| Nothing true is known | The screen says so in a few words |

## 15. Conformance

A receiver declares the profiles it implements. **Core** is required, the others build on it.

| Profile | A receiver of this profile |
|---|---|
| Core | Parses 4.1 from text split at any position; performs `add`, `scene`, `patch`, `remove`; implements 4.5, `now`, `+` and `after:`; fits and contains places (6.1); has both walls of 13 |
| Continuous | Implements chapter 10 and `moment`; never shows a cut or an empty stage |
| Live | Writes the signals of 6.3 in every frame; performs the creature; offers `next`; shows the place of a `hand` as alive |
| Performance | Implements chapter 12 with all anchors of chapter 5; follows a seek |
| Matter | Implements chapter 7, with lasting videos and solids, anchors and choices |

A **sender** conforms when its cues match 4.1, stay inside the sizes of chapter 8, use only ids, keys and facts it was given or created, and
send a lead that answers the question by itself.

Tests that tell a conforming receiver from one that only looks right:

| No. | Input | Required result |
|---|---|---|
| 1 | Any stream, delivered one character at a time | The same cues as in one piece |
| 2 | `<cue id="a" place='0 0 1 1' x="a>b">1</cue>noise<cue id="b"/>` | Two cues; the second is empty |
| 3 | A cue whose style says `#lead .v{...}` in the cue `id="lead"` | The rule applies |
| 4 | Two cues, each with its own gradient `id="g"`, one red and one blue | One red and one blue thing |
| 5 | `align="left top"` | Treated as absent: centred |
| 6 | `at="after:nothing"` | Never performed, and other cues are not delayed |
| 7 | `at="+0.6s" until="+1.4s"` | Visible between the two times; dropped if it arrives after the second |
| 8 | `id="w" at="section:0"` arriving after `id="w" at="section:1"` was performed | The later section stays |
| 9 | The same `id` in two streams of one moment | Two things |
| 10 | `moment`, then a cue with an id from before | The old thing becomes the new one; no frame without either |
| 11 | The fragments of 13.3 | No foreign request and no code, with each wall alone |
| 12 | A cue is replaced while its video plays or its solid is turned | Playback and pose continue |

## 16. Worked examples

These are recordings of real sessions with Claude Opus 5.6, on the 475 by 751 cover screen of a foldable phone. Times are seconds after the
stream began. Line breaks were added, and `…` marks what was left out. The complete, unedited streams of the first two are in
[`design/cuestream`](design/cuestream/), one JSON message per line, with `dt` in seconds. The pictures were taken by replaying the
recordings with two edits: a place name was removed from the weather screen that precedes the first example, and `#id` selectors were
replaced by `:scope`, because the reference does not support the former yet.

### 16.1 Advice: "저녁에 나가는데 뭐 입을까?"

The weather was on the screen, and this question had been predicted. Everything already written was sent at once; the picture at the top of this
document shows the transformation. The rest followed live.

![Three stages of the outfit answer](design/cuestream/outfit.webp)

```html
0.00  <cue id="scene" op="scene" palette="#1B2A4A #3D4F7C #E8956B #FFD9A0 #F4EDE4" ink="#FFF3E2"
        bg="linear-gradient(180deg,#14203C 0%,#2C3C68 48%,#8A5F74 80%,#D98A66 100%)" camera="0"></cue>
0.00  <cue id="lead" layer="text" place="0.08 0.08 0.84 0.25" align="left top"><style>.a{font-size:2.6em;font-weight:800;
        line-height:1.12;letter-spacing:-.03em}.b{font-size:.95em;margin-top:.6em;opacity:.88}</style>
        <div class="a">두툼한 코트에<br>목도리</div><div class="b">저녁 6시 4.4°, 밤 9시엔 2.0°까지 내려가요</div></cue>
0.00  <cue op="hand" id="sky" place="full">낮 하늘이 해넘이 뒤의 맑고 찬 남색 저녁으로 이어지게, …</cue>
0.00  <cue op="hand" id="velody" place="0.2 0.36 0.6 0.32">빛나는 벨로디가 도톰한 코트를 입고 살구색 목도리를 두른 채 …</cue>
0.00  <cue op="hand" id="hours" place="0.08 0.71 0.84 0.21">18시 4.4°, 20시 2.6°, 22시 2.0°를 왼쪽에서 오른쪽으로 낮아지는
        부드러운 실 한 가닥으로 잇는다. 목도리에서 풀려나온 실처럼 그리고, …</cue>
0.00  <cue op="next" id="n1" key="weather.night_return" ask="밤 11시쯤 들어올 땐 얼마나 추워?"></cue>
0.00  <cue op="next" id="n2" key="outfit.tomorrow" ask="내일은 뭐 입으면 돼?"></cue>
0.00  <cue id="sky" layer="back" place="full"> … </cue>                       essential, then at once the richer version
0.00  <cue op="velody" id="velody" place="0.2 0.36 0.6 0.32" palette="#FFD9A0 #E8956B #FFF3E2" shape="0.25" mood="happy">
        <svg viewBox="-100 -100 200 200"><path d="M-50 30Q-72 58-70 92Q0 104 70 92Q72 58 50 30Q0 52-50 30Z" fill="#3D4F7C"/>
        <path d="M0 44V97" stroke="#1B2A4A" stroke-width="3"/><path d="M34 40Q62 34 92 46L88 62Q60 52 32 56Z" fill="#E8956B"/>
        <path d="M-54 24Q0 52 54 24Q62 38 50 46Q0 68-50 46Q-62 38-54 24Z" fill="#F4A982"/></svg></cue>
10.2  <cue op="velody" id="velody" …> … </cue>                               the coat gets buttons, the scarf moves
26.1  <cue id="hours" layer="info" place="0.08 0.71 0.84 0.21"> … </cue>       the thread with three temperatures
33.2  <cue id="hours" …> … </cue>                                            the thread is knitted and sways
```

The answer is the coat. No component library has a creature that wears the answer, or a chart that is the wool of its scarf. The stream
also shows an error to learn from: `align="left top"` is not in the grammar, so the lead was centred in its place.

### 16.2 How something works: "해파리는 왜 빛나?"

![Three stages of the jellyfish answer](design/cuestream/jellyfish.webp)

```html
1.7   <cue id="scene" op="scene" palette="#04101f #0b2f4f #1fb6c9 #8ff5e0 #f3a6d8" ink="#eafcff"
        bg="radial-gradient(circle at 50% 60%, #0b2f4f 0%, #061a31 50%, #04101f 100%)" camera="0"></cue>
2.9   <cue id="lead" layer="text" place="0.08 0.09 0.84 0.2" align="center middle"><style>.a{font-size:2.6em;font-weight:800;
        line-height:1.15}.b{font-size:.95em;margin-top:.5em;opacity:.85}</style><div class="a">지키려고 빛나요</div>
        <div class="b">몸속 발광 물질이 반응하며 내는 빛이에요</div></cue>
4.4   <cue op="hand" id="deepsea" place="full">칠흑 같은 깊은 바다를 그림으로 그려 영화처럼 살아나게 한다. …</cue>
5.7   <cue op="hand" id="reason" place="0.08 0.74 0.58 0.17">빛의 쓰임을 작은 그림과 짧은 말 두 가지로 보여준다: …</cue>
6.5   <cue op="hand" id="velody" place="0.7 0.74 0.23 0.17">빛나는 작은 벨로디가 해파리를 올려다보며 같은 박자로 …</cue>
6.9   <cue op="next" id="n1" key="jellyfish.glow_mechanism" ask="몸에서 어떻게 빛을 만들어?"></cue>
7.2   <cue op="next" id="n2" key="jellyfish.sting" ask="빛나는 해파리는 독이 있어?"></cue>
9.1   <cue op="velody" id="velody" place="0.7 0.74 0.23 0.17" palette="#8ff5e0 #1fb6c9 #f3a6d8" shape="0.55" mood="surprise"> … </cue>
9.2   <cue id="reason" layer="info" place="0.08 0.74 0.58 0.17" align="start center"> …
        <p><i></i><b>번쩍! 적을 놀라게</b></p><p><i></i><b>반짝, 먹이를 꾀기도</b></p>
        <small>모든 해파리가 빛나는 건 아니에요</small> … </cue>
10.6  <cue id="deepsea" layer="back" place="full"><style>.d{position:absolute;inset:0;background:radial-gradient(circle at 50% 56%,
        #1fb6c966,#061a31 38%,#020a14 75%)}.d figure{position:absolute;inset:0;margin:0}</style><div class="d">
        <figure data-material="pic-00f1b4dced7c.webp" data-shape="tall"></figure></div></cue>
16.4  <cue op="velody" id="velody" …> … </cue>                               the creature grows tentacles
17.5  <cue id="deepsea" …> … </cue>                                          veil for the words, plankton, "상상으로 그린 그림"
23.7  <cue id="reason" …> … </cue>                                           a fish that flees, a shrimp that is drawn in
```

The hand asked for a painted picture with `data-picture`. What the stage received is shown: the server had
already replaced the request by keys. The sender labelled the picture as imagination by itself.

### 16.3 A song: "비 오는 날 퇴근길에 힘이 나는 노래를 하나 만들어서 불러 줘"

The song was written, sung, timed and staged. While it was being recorded, an ordinary answer held the screen. A `moment` then turned that
into the stage of the song. Times here are seconds of the recording; the music began at 51.2.

![Six moments of the song](design/cuestream/song.webp)

```html
43.3  {"type":"data","key":"music","value":{…}}
45.1  <cue id="scene" op="scene" palette="#0b1626 #24405e #ff9f4a #ffe0a8 #6fc3d6" ink="#fff3df"
        bg="radial-gradient(circle at 50% 52%, #4a3a3f 0%, #24405e 38%, #0b1626 100%)" camera="0"></cue>
45.9  <cue until="line:0+0.4s" id="lead" layer="text" …> … <div class="a">빗속에 안겨봐</div> … </cue>
51.2  {"type":"play"}
54.3  <cue id="l3" line="3" at="line:3-0.15s" layer="text" split="chars" place="0.09 0.13 0.82 0.36" align="center center" out="1.1s">
        <style>
        .w{font-family:'Gowun Batang',serif;font-weight:700;text-align:center;line-height:1.32;color:#fff3df}
        .a{font-size:1.5em;letter-spacing:.06em}
        .b{font-size:2.7em;letter-spacing:-.01em;white-space:nowrap}
        .u{display:inline-block;opacity:.42;transform:translateY(calc(var(--i)*-.035em)) rotate(-3deg); … }
        .u.on{opacity:1;color:#ffe0a8;transform:none;text-shadow:0 2px 8px #0b1626,0 0 .5em #ff9f4acc} …
        </style><div class="w"><div class="h"><div class="a">오늘도 참 많이</div><div class="b">애썼지</div></div></div></cue>
62.4  <cue id="l8" line="8" at="line:8-0.15s" layer="text" split="chars" place="0.06 0.08 0.88 0.46" out="0.7s" …>
        … .b .u.on{color:#ffe0a8; … text-shadow:0 0 .12em #ff9f4a,0 0 calc(.4em + var(--pulse)*.3em) #ff9f4a;animation:f .5s steps(5)}
        @keyframes f{0%,40%{opacity:.35}20%,60%{opacity:1}75%{opacity:.6}} …
        <div class="a">젖은 하루 끝에도</div><div class="b">불은<br>켜지고</div> … </cue>
65.6  <cue op="velody" id="velody" at="section:3" place="0.27 0.68 0.46 0.29" palette="#ff9f4a #ffe0a8 #6fc3d6" shape="0.7" mood="calm">
        … <circle r="98" fill="url(#vg)" style="opacity:calc(.45 + var(--energy)*.5)"/> … </cue>
74.2  <cue id="world" layer="back" place="full" at="section:3">
        … .bk{opacity:calc(.3 + var(--bass)*.5 + var(--pulse)*.1)} .dr{opacity:calc(.6 + var(--high)*.4)} … </cue>
```

In "불은 켜지고", "the lights come on", each character flickers like a lamp when it is sung. The line was written 31.6 s before it was due.

## 17. Measurements

All figures come from the reference implementation on 22 December 2026, one workstation and Claude Opus 5.6. The samples are small. They show
the order of magnitude and are not a benchmark.

**Time to an answer.** Eight recorded answers with three or four hands, measured from the start of the stream, when the facts are known:

| | Median | Range |
|---|---|---|
| Light on screen | 1.7 s | 1.4 to 4.8 s |
| The answer on screen | 2.8 s | 2.5 to 5.9 s |
| Every part in its first form (25 parts) | 13.3 s | 10.6 to 19.5 s |
| Complete with all richer versions | 26.0 s | 18.7 to 33.8 s |
| From naming a part to its first form | 4.6 s | 2.6 to 13.3 s |
| Length of all cues | 10,100 characters | 8,000 to 14,900 |

**Looking up the facts** comes before that. In eight spoken questions it took 1.0 to 9.4 s in seven cases and 22.1 s for an exchange rate that
needed a live web search. In that case the look-up decided how long the person waited, not the drawing.

**Prepared answers.** Two recordings start at 0.0 s with everything written so far.

**The unit.** 353 recorded cues have a median of 531 bytes, a 90th percentile of 2,328 and a maximum of 5,591. The grammar of 4.1 matches all
attributes of 327 of them. The other 26 are 25 times a word like `middle` or `top` in `align`, and once a sentence in `mood`.

**A song.** 51 s from the request to the first note, including writing, singing and analysis. All 20 lines arrived before they were due, the first
by 0.5 s, the second by 4.9 s, the last by 65.8 s. The first of the seven backdrops was 6.5 s late, the others 10.7 to 48.8 s early.

**From message to screen.** A cue of 3 KB with 60 shapes was performed 27 ms after its message at the median, 36 ms at the 95th percentile, in 40
trials on this workstation. A phone was not measured.

**Continuity.** One transformation between two full screens, filmed at every painted frame: 203 frames, about 57 frames per second, never more than
67 ms without a new frame. The largest change between two consecutive frames was 13% of the difference between the two screens, about 0.56 s
after the start.

Not measured: whether people understand these screens faster than cards, frame rates on the phone, contrast over moving backgrounds, and
behaviour with weaker models over many questions.

## Annex A. State of the reference implementation

As of commit `bdac4b7`. Several of these points are being worked on for Velody 1.1; this list describes what was tested, not what is planned.

| Topic | This text | `backend/stage` at that commit |
|---|---|---|
| `#<id of the cue>` in styles (4.5) | Addresses the cue | Matches nothing. 56 of 353 recorded cues use it and lose those rules |
| Element ids (4.5) | Local to the cue | Shared by the page. Two gradients with the same id show the first one twice |
| Reserved names (4.5) | Cannot collide | The runtime uses the class `w` for travelling words. 64 recorded cues use a class `w` of their own |
| Unknown time anchor (4.1) | Counts as absent, so the cue is performed now | The same |
| Unknown `op` (4.1) | The cue is ignored | It is performed as `add` |
| Late cue against a newer one (5) | The newer one stays | The late cue replaces it |
| `fit="width"` | Not defined | The first draft had it; the code treats it as `contain` |
| Pictures (7.1) | Cover their place | Shown whole. A tall picture leaves empty sides on a wide screen, because a later style rule of equal weight wins |
| `button data-say` (7.4) | Allowed | Removed |
| `data-at` (7) | Defined | Not implemented |
| Solids in the looked-up facts (7.1) | Offered | The stage can show them; the look-up does not find them yet |
| `moment` (9.1) | Sent by a server that starts a moment | Sent before a song only. Otherwise the page acts on its own `open` |
| Several requests (9.3) | Share the screen | A new request cancels the one before it. A fixed demonstration shows three at once |
| Seek (5, 12.2) | Everything follows | Performed cues are not brought back after a seek to an earlier position |
| Known word times (12.3) | Used | Only line times are known; words are spread over the line |
| Security (13) | Both walls | The gaps of 13.3, and no policy |
| Touch (13.1) | Only on `data-say`, videos and solids | A cue can take touches with the CSS property `pointer-events` |
| Access | Token except from the same machine | No check on the stage server |
| Reduced motion (14) | Respected | Left to the sender, which often writes a media query |
| After a reconnection (14) | The stream continues | The screen stays; the stream that was running is lost |
| Prepared answers out of date (11.2) | Discarded | Kept until the server restarts |

Prompt and runtime also disagree in one place. The prompt for the opening calls places "fractions of the screen"; the system prompt and the
runtime use the safe area.

## Annex B. Sources

Read on 22 December 2026.

1. A2UI v1.0 Protocol Specification, last updated 15 December 2026. https://a2ui.org/specification/v1.0-a2ui/ . Announcement of 11
   November 2026: https://developers.googleblog.com/en/a2ui-10-build-delightful-fast-reliable-agentic-experiences/
2. A2UI, Catalogs. https://a2ui.org/concepts/catalogs/
3. A2UI, When to Use A2UI, 4 December 2026. https://a2ui.org/when-to-use-a2ui/
4. SEP-1865, MCP Apps, stable version of 26 January 2026.
   https://github.com/modelcontextprotocol/ext-apps/blob/main/specification/2026-01-26/apps.mdx
5. Y. Leviathan et al., Generative UI: LLMs are Effective UI Generators, arXiv:2604.09577, 2026. https://arxiv.org/abs/2604.09577
6. OpenUI, The State of Generative UI in 2026, 10 June 2026, written by the makers of OpenUI Lang.
   https://www.openui.com/blog/state-of-generative-ui-report
7. J. Wu, D. Masson, AInimation: Animating from Prompt to AI-Generated Responses, arXiv:2607.18507, 2026.
   https://arxiv.org/abs/2607.18507
