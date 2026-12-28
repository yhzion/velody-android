# Conversation support

In this mode, Velody listens to the conversation around you and shows helpful information on cards. Velody stays silent the entire time the mode is on.

## Turning Conversation support on and off

- Tap "Conversation support" at the top of the screen and turn on the switch. You can also say "대화 지원 켜 줘" or "회의 지원 시작해".
- Turn it off the same way. Say "대화 지원 꺼" or turn off the switch.
- The server remembers whether Conversation support is on for each phone. Even if the connection drops or the server restarts, Velody won't suddenly speak up in the middle of a meeting.

| | Conversation support off | Conversation support on |
|---|---|---|
| **Microphone on** | Velody listens and answers aloud | Velody listens, transcribes the conversation, and helps only through cards |
| **Muted** | Velody listens only while you press and hold the screen and answers aloud | Transcription pauses. Velody treats anything you say while pressing and holding the screen as addressed to Velody and answers with a card |

Mute controls whether the microphone is open. Conversation support controls what Velody does with what it hears. That's why you can switch them on and off independently. When you turn off Conversation support, the microphone returns to its previous state.

## Cards

- **Cards that appear without prompting**: Unfamiliar terms, people, companies and products, incorrect figures, and decisions made in a meeting. Velody won't explain the same thing twice within 45 minutes and spaces cards more than 25 seconds apart.
- **Cards that appear as soon as you ask**: "이게 뭐야?", "그 사람이 누구야?", "벨로디, ...". You can also type your question.
- **Cards that appear as soon as you mention something**: Bible verses (개역한글) and hymn sheet music (from 새찬송가, found online).
- The model chooses the card layout: short text, a photo, several photos, a table, a large number, a list, or a comparison. The model only fills in the template. `backend/stage/web/cards.js` renders the card. The model uses only numbers and names found in the sources it retrieves.
- **When cards close**: Cards close automatically after you've had time to read them (8–20 seconds). Answers to your questions stay up for 45 seconds. Bible verses and hymns stay up until the next one appears. Tap a card to pin it, or swipe it away or tap × to dismiss it.
- Card types you often dismiss appear less frequently. This applies only to types you've seen more than 6 times in the past 30 days.
- Velody doesn't carry out requests like "메일 보내 줘". Instead, a card asks whether to turn off Conversation support and carry out the request. Nothing anyone says in a meeting becomes a command.

## Records and summaries

Velody saves what it hears as text only in `~/.local/share/velody/support.db`. It doesn't save audio, and only your user account can read the file. After more than 20 minutes of silence, a new record begins. Velody organizes each completed record into a summary, decisions, and action items. You can view, search, and delete records under "History". If you have more than 60 records, tap "Show earlier conversations" to see more. Deleting a record also removes it from memory.

**Daily summary**: Tap a date in the record list to see a chronological summary of the day's events along with that day's records. Velody creates and saves the summary the first time you open it and updates it only when there's more conversation to include. It uses the summaries of completed records and the transcripts of records that don't yet have summaries. Deleting any record for the day also deletes the daily summary. The next time you open it, Velody rebuilds it from the remaining conversation. Each record belongs to the day it started. The summary excludes anything that happened while the microphone was muted or Conversation support was off.

Here's where what Velody hears goes:

- Audio transcription and sound classification take place entirely on this workstation. Service logs don't contain transcripts.
- Glimmer runs on this workstation and handles card selection and summarization. If Glimmer can't respond, no external model takes over. In the meantime, questions get a card that says "답하지 못했어요", and Velody tries to generate summaries again later. If you explicitly select an external model in the app's model picker, Velody sends the work to that model.
- For cards that need sources, Velody searches the web and encyclopedias using queries written by Glimmer. Glimmer is instructed to leave the names of people nearby, company names, and monetary amounts out of search queries. Velody always looks up and verifies terms, people, companies, products, places, and answers to questions. The model selected under "대화 지원 카드" (Conversation support cards) fills in the card template. It sees the question and the last few lines of conversation. The default, Claude Sonnet 5.6, is an external service. If this information needs to stay on the workstation too, change "대화 지원 카드" to Glimmer. This setting is independent of "화면 만들기" (Create screens), which renders the usual response screen. The model selected under "그림과 영상 보기" (View images and videos) chooses photos for cards. It sees only the name of the subject and the photos found online.

Velody keeps a written record of what people around you say. If transcription could be an issue, let them know before turning on Conversation support.

## How to check that Conversation support is working

Turn on the mode, say something, then run the following on the workstation.

```bash
journalctl --user -u velody-gateway -u velody-stage --since today -o cat | grep -E ' (velody\.support|cards) '
```

Logs contain only lengths, counts, types, and elapsed times, not what Velody heard or what appeared on the cards. As the following lines appear in order, each one tells you the process has worked up to that point.

| Log entry | Meaning |
|---|---|
| `conversation support on` | Conversation support is on |
| `sound from the microphone arrives` | The server is receiving microphone audio |
| `of sound understood in` / `not written down (…)` | Velody transcribed the speech. If it discarded it, the reason appears in parentheses |
| `line written` | Velody added a line to the record |
| `looked at … new line(s)` | The language model selected a card. The entry shows the card type and the setting the model detected. If you turned off the mode in the meantime, the entry ends with `nothing comes of it` |
| `card of kind … held back: …` | The entry explains why Velody didn't show the selected card |
| `card <종류> <번호>` | Velody sent the card to the display server |
| `card <번호> … laid as …: sent to the page` | The display server sent the card to the open page. If the page didn't receive it, the entry says `the page did not take it`. If no page was open, it says `no page is open` |
| `conversation support off after …` | When the mode turns off, one line lists the total audio duration, lines written, utterances discarded, selection attempts and failures, and number of cards |

## How Velody recognizes the setting

Velody considers both what's said and what it hears (speech, singing, a sermon, a meeting, or the sounds inside a car). It changes the setting only when the model identifies the same setting twice in a row. If unsure, it asks once on a card. If you select a setting or tell Velody what it is, your choice takes precedence.

Velody filters out singing from songs playing on the phone by matching what it hears against the lyrics. It writes only `노래` in the record.

## Components

| File | What it does |
|---|---|
| `backend/support.py` | Listens, recognizes the setting, selects cards, and generates summaries |
| `backend/support_store.py` | Stores the on/off state, records, cards, summaries, and daily summaries |
| `backend/scripture.py` | Detects Bible references and hymn numbers in speech |
| `backend/stage/cards.py` | Finds sources and photos and fills in card templates |
| `backend/stage/web/cards.js`, `records.js` | Displays cards, the switch, and the records screen |
| `backend/senses.py`, `tools/senses/server.py` | Provides `velody-senses`, the service that distinguishes sounds and meanings |
| `backend/recall.py` | Retrieves past conversations |
| `backend/model_scout.py` | Finds and downloads models from Hugging Face |
| `backend/growth.py` | Tracks card preferences and Velody's recurring mistakes. Reviews logs nightly and asks in a card whether to fix a mistake at most once during the day |
| `deploy/roll.py` | Switches the server to a new version when no one is using it |

If a new version contains Rust source code, `deploy/roll.py` builds it and tries to load it before waiting for the server to become idle. If the build fails, the current version keeps running. `--dry` also runs the build but doesn't put the output in the production directory. Previous builds remain available for rollbacks.

Velody blocks sound in one place. While the mode is on, `PhoneSession.send_audio` and `send_json` drop all audio and all requests to start music. No matter what tries to play sound, it can't get past the gateway. Only YouTube videos on the screen bypass the gateway, so videos that open while the mode is on start muted. Songs and videos already playing when you turn on the mode keep playing because you started them yourself. What Velody hears goes only to `Support.listen` and never reaches the component that performs actions.

## Why we chose these models

We took these measurements on this workstation on 2026-12-25.

**Audio** (10 seconds each of real recordings: a sermon, a hymn, a Korean pop song, karaoke, a National Assembly session, a café, and driving)

| Model | Speech vs. singing | Setting recognition | Time to process 10 seconds of audio |
|---|---|---|---|
| `facebook/pe-a-frame-small` (selected) | Korean pop song 0.80, hymn 1.00, sermon 0.36 | Distinguished a sermon, a meeting, a café, and the inside of a car | GPU 36 ms, CPU 1.9 s |
| `mispeech/ced-mini` | Failed to recognize Korean pop songs as singing (0.03–0.12) | Limited to 527 predefined categories | CPU 44 ms |

The scores are the fraction of time the model detected "사람들이 노래한다" (people singing).

**Semantic search** (533 conversations with Boss, 47 paraphrased questions)

| Method | First result | Top five | Top eight |
|---|---|---|---|
| Text matching | 19% | 36% | 40% |
| `Qwen/Qwen3-Embedding-0.6B` | 32% | 66% | 70% |
| `google/embeddinggemma-2` (selected) | 32% | 68% | 81% |

We don't combine semantic search with text matching because doing so drops the top-five hit rate to 57%. In end-to-end tests, Velody used to answer 0–1 of the 47 questions correctly. Across three runs, it now gets 35–38 right and 4–6 wrong. Of 78 known facts about Boss, 55 previously never reached the model. When asked about 24 of those 55 facts, Velody retrieved 20.

**Card selection** (91 scenarios not used to refine the prompt. Three runs per scenario for Glimmer, one for Sonnet)

"Mid-meeting" means three other topics have already come up and their cards have already appeared. This more closely resembles a real meeting.

| Model and prompt | Scenario | Correct cards | Missed cards | Unnecessary cards shown | Median |
|---|---|---|---|---|---|
| Glimmer, previous prompt | Start | 126 / 153 | 10 | 6 / 120 | 1.2 s |
| Glimmer, previous prompt | Mid-meeting | 116 / 153 | 20 | 9 / 120 | 1.3 s |
| Glimmer, current prompt (selected) | Start | 136 / 153 | 1 | 3 / 120 | 2.4 s |
| Glimmer, current prompt (selected) | Mid-meeting | 135 / 153 | 2 | 1 / 120 | 2.4 s |
| Claude Sonnet 5.6, previous prompt | Mid-meeting | 48 / 51 | 0 | 1 / 40 | 2.4 s |
| Claude Sonnet 5.6, current prompt | Mid-meeting | 47 / 51 | 1 | 0 / 40 | 3.3 s |

In the remaining cases, a card appeared but covered the wrong subject or was the wrong type. Given lyrics from six songs, Glimmer identified the song in all 18 trials (20 of 24 with the previous prompt). Glimmer answers immediately without a separate thinking step, so we ask it to copy out the new speech and list the questions, numbers, decisions, songs, and names in it before choosing a card. Sonnet makes good choices without these steps, and adding them slows it down. All scenarios are fictional conversations in `backend/tests/support_talk.json`. You can repeat the measurements with `backend/tests/real_support.py`. We measured the times with eight requests running at once.

Glimmer sometimes gets the short descriptions wrong. So even when the model is confident, Velody always checks terms, people, companies, places, songs, and answers to questions against web sources and corrects the descriptions. It also checks numbers such as years and distances. Unprompted cards appear only after verification. If verification fails, they don't appear. When you ask a question, the title and "찾는 중" appear immediately. Velody fills in the description after checking it. Photos may appear later than the description. If Velody ultimately can't verify the information, it adds "웹에서 확인하지 못했어요". A card also counts as unverified if none of the retrieved text supports it and Velody can't cite a source. Calculations, meeting decisions, and answers found in past conversations appear immediately without verification. For calculations, Glimmer writes only the expression, and a program evaluates it. If the expression includes a large number that wasn't spoken, Velody looks it up separately instead of answering immediately. The card shows both the expression and the result. When we asked each of 12 spoken math questions five times and Glimmer did the arithmetic itself, 16 of 55 answers were wrong. Now, with 18 questions asked five times each, 5 of 90 answers are wrong. In those cases, Velody misheard a number or set up the expression incorrectly. We used the live process to fill in 52 cards about terms, people, and places and had another model (Claude Opus 5.6) evaluate them. The number of incorrect cards fell from 8 to 2.

**Verification time** (40 cards not used to refine the prompt, written by Claude Sonnet 5.6)

| Method | Median | 90th percentile | Longest | Correct | Incorrect | Not shown |
|---|---|---|---|---|---|---|
| Wait for photos and 3D models too (1.2.11) | 10.2 s | 11.4 s | 11.7 s | 35 | 3 | 2 |
| Wait only for the facts (1.2.12) | 6.2 s | 7.8 s | 8.6 s | 36 | 2 | 2 |
| Look up by name immediately and skip summarization (current) | 3.1 s | 4.0 s | 10.5 s | 37 | 0 | 3 |

We selected cards anew for each measurement, so the three rows don't cover exactly the same cards. Velody now writes the search query and encyclopedia entry title when it selects a card, so it doesn't need to ask the model again what to look up. Instead of summarizing the retrieved text, it trims it to just over 3,000 characters and passes it directly to the model writing the card. If it can't find supporting evidence, it plans a new search and tries again as before. Those cards take 7–11 seconds. Weather, market prices, and directions use this planned search from the start.

Writing time depends on the model that writes the card. With the same source material, the median is 2 seconds for Sonnet 5.6 and 4.1 seconds for GPT-6.3 Astra. Both are accurate, with 42 of 44 cards correct and 77 of 78 correct, respectively. We don't recommend Glimmer (1.6 seconds, 40 of 44 correct) or Haiku (1.4 seconds, 37 of 44 correct) because they make more mistakes.

We couldn't shorten card selection time (about 3 seconds for a single request). Skipping the step where the model copies out the new speech saves 0.8 seconds, but unnecessary cards mid-meeting rose from 4 to 11 in 82 trials. Starting before the speaker finishes also increases unnecessary cards (from 3 to 13 in 66 trials). For short utterances, Velody waits 6 seconds before checking, but now checks sooner if it hears 2 seconds of silence.

**Giving the transcription model context** (24 synthesized sentences): Providing names and terms from the current conversation increased the number of sentences with correctly transcribed terms from 7 of 12 to 11 of 12. The 12 everyday sentences were unchanged. When there's only background noise, the model sometimes lists the words it was given. Velody discards those lines.

**Time from the end of speech to a card** (synthetic meeting and worship service audio played through the live system): Bible verse 0.2 seconds, hymn sheet music 1.6 seconds, "큐드란트가 뭐야?" 2.5 seconds. For cards that need to look up sources, the description appears 7–11 seconds after the speaker finishes (with GPT-6.3 Astra writing the card, compared with 8–23 seconds in 1.2.12 using the same audio).
