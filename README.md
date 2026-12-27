<img src="docs/design/icon.png" width="128" alt="헤드폰을 쓰고 웃는 벨로디">

# Velody for Android

벨로디(Velody)는 Galaxy Z Fold8에서 동작하는 개인 음성 비서입니다. 보스(사용자)가 말하면 목소리로 답하고, 동시에 폰 화면 전체가 그 답이 됩니다.

1.1의 화면에는 카드도, 정해진 배치도 없습니다. 언어 모델이 질문마다 화면을 새로 쓰고, 폰은 조각이 도착하는 대로 그립니다. 다음 답은 앞 화면이 변해서 됩니다.

![저녁 날씨 화면이 옷차림 답으로 변하는 과정](docs/design/cuestream/transformation.webp)

![벨로디가 직접 만든 노래 "우산 아래 작은 불빛"의 공연 장면](docs/design/cuestream/song.jpg)

| 문서 | 내용 |
|---|---|
| [Cuestream 규격](docs/cuestream.md) | 화면을 스트리밍하는 방식의 표준. 영어 본문과 한국어 요약, 실제 예제, 측정값 |
| [구성 요소 사이의 계약](docs/cuestream-contract.md) | 앱, 게이트웨이, 스테이지 서버가 주고받는 메시지 |
| [메일과 일정 연결하기](docs/connectors.md) | 회사 Microsoft 365와 구글 계정을 연결하고 끊는 법, 관리자가 승인하는 것, 무엇을 읽고 무엇을 바꾸는지 |
| [회사 일정 주소 넣기](docs/company-calendar.md) | 계정을 연결할 수 없을 때 Outlook이 게시한 주소로 일정만 읽는 법 |
| [대화 지원](docs/conversation-support.md) | 회의나 예배에서 소리 없이 듣고 카드로 돕는 모드. 음소거와의 관계, 기록, 고른 모델과 측정값 |
| [변경 기록](CHANGELOG.md) | 버전별로 달라진 점 |

## 할 수 있는 일

| 이렇게 말하면 | 이렇게 합니다 |
|---|---|
| "저녁에 나가는데 뭐 입을까?" | 예보를 확인해 옷차림으로 답하고, 그 옷을 그림으로 보여 줍니다 |
| "해파리는 왜 빛나?" | 자료를 찾아 한 문장으로 답하고, 원리를 그림으로 보여 줍니다 |
| "배경화면을 지도로 띄우고 내 위치를 보여 줘" | 실제 지도를 화면 전체에 깔고 지금 있는 곳을 가운데에 표시합니다 |
| "서울역까지 안내해 줘", "가까운 주유소로 길 안내해", "걸어서 안내해 줘" | 화면 전체가 건물이 선 3D 밤 지도가 되어 따라옵니다. 다음 회전과 도착 시각을 보여 주고, 회전마다 말해 줍니다. 길을 벗어나면 새로 찾습니다. 차인지 걷는지는 저절로 알아냅니다. 뒤 카메라가 길을 보게 거치하면 주변의 차와 사람을 3D로 세워 보여 줍니다. ["안내 그만"이나 화면의 "안내 종료"로 끝냅니다](docs/navigation.md) |
| "뮤를 3D로 만들어서 보여 줘" | 공개된 3D 모델을 찾아 보여 줍니다. 없으면 찾은 사진의 배경을 지우고 워크스테이션에서 3D로 만듭니다. 손가락으로 돌려 볼 수 있습니다 |
| 화면의 사진이나 오려낸 그림을 보고 "이거 3D로 보여 줘" | 그 그림의 물건을 3D로 만듭니다. 30~70초 동안은 오려낸 그림이 먼저 보입니다. 실제 사람의 사진은 만들지 않습니다 |
| "유튜브에서 한옥 짓는 영상 틀어 줘" | 재생이 허용된 영상을 찾아 화면 안에서 틉니다 |
| "비 오는 날 퇴근길에 힘이 나는 노래를 만들어서 불러 줘" | 가사를 쓰고 노래를 녹음한 뒤, 가사와 배경을 박자에 맞춰 공연합니다 |
| "신나는 겨울 노래 틀어줘" | 곡을 골라 보여 주고, 승인하면 재생합니다 |
| 노래가 나오는 동안 "이 노래 누가 불러?"라고 물으면 | 답을 노래 위에 카드로 보여 줍니다. 노래는 그대로 나가고, 카드는 읽고 나면 저절로 사라집니다 |
| "오늘 내 일정 알려 줘" | 회사 Outlook 일정을 읽어 말하고, 그날의 일정을 화면에 그립니다. [한 번 연결](docs/connectors.md)해 두어야 합니다 |
| "새 메일 왔어?" | 허락을 받은 뒤 구글 메일과 [연결해 둔](docs/connectors.md) 회사 메일을 읽고 간추려 말합니다. 화면과 기억에는 남기지 않습니다 |
| "내일 3시에 치과 일정 넣어 줘", "그 광고 메일 지워 줘" | 회사와 구글 계정의 일정을 넣고 고치고 지우고, 메일을 보내고 휴지통·보관함으로 옮깁니다(지메일은 스팸함도). [바꾸기 전에 버튼](docs/connectors.md#8-바꾸는-일)으로 확인합니다 |
| 노래 후반에 벨로디가 마이크를 건네면 | 화면의 가사를 함께 부르면 됩니다. 어울리는 노래에서만 나오고, 부르는 소리는 부탁으로 듣지 않습니다 |
| "직원들이 신년이라 모였는데 자기소개랑 힘이 되는 말 좀 해 줘" | 앞에 있는 사람들에게 바로 인사와 농담을 건네고, 그사이 회사를 찾아보고 그 사람들에게 맞는 이야기로 이어 갑니다 |
| "대화 지원 켜 줘" | 소리를 내지 않고 곁에서 오가는 말을 적으면서, 모르는 말과 필요한 정보를 [카드로 보여 줍니다](docs/conversation-support.md). 예배의 말씀과 찬송, 회의에서 정한 것도 나옵니다 |
| 화면의 "대화 지원" → "기록"에서 날짜를 누르면 | 그날 대화 지원으로 적어 둔 말을 모아, 어떤 일이 있었는지 [하루 요약](docs/conversation-support.md#기록과-요약)으로 보여 줍니다. 그날의 기록을 눌러 오간 말을 그대로 읽을 수도 있습니다 |
| "보관함 보여 줘", "지난주에 맡긴 일 보여 줘" | 저절로 남은 대화와 맡긴 일을 화면에 보여 주고 간추려 말합니다 |
| 화면 오른쪽 위의 보관함 아이콘을 누르면 | 맡긴 일과 대화를 읽고 낱말로 찾습니다. 맡긴 일이 저장한 문서는 눌러서 바로 읽습니다. 새로 끝난 일의 개수가 아이콘에 붙습니다 |
| "어제 얘기한 거 팟캐스트로 만들어 줘" | 보관함의 내용을 두 목소리가 이야기하는 팟캐스트로 만들어 틀어 줍니다 |
| "지난번 회의에서 가격을 얼마로 정했지?" | 전에 나눈 말과 회의 기록에서 뜻이 같은 것을 찾아 답합니다 |
| "지금 내가 결정해야 하는 거 있어?" | 작업 세션을 살펴 결정이 필요한 일을 쉬운 말로 알려 줍니다 |
| "다른 폰에서 팀즈 공지 확인해 줘" | 컴퓨터에 무선 디버깅(adb)으로 이어진 안드로이드 폰의 화면을 읽고 눌러 확인합니다. 벨벳 폰은 허락 버튼 없이 바로 확인하고, 다른 폰은 그 일에서 처음 한 번만 누르면 됩니다. 어느 폰이든 보내기, 전화, 삭제, 결제처럼 되돌리기 어려운 것과 화면에 이름이 없는 곳을 누를 때만 다시 묻습니다. 화면의 글과 사진은 언어 모델 회사로 보내집니다 |
| "벨로디 설정에 이런 기능 추가해 줘" | 구현을 맡기고, 병합 전에 물어서 화면의 버튼을 누르거나 “벨로디, 승인”이라고 말해야만 적용하고, 새 버전이 나오면 폰 업데이트까지 이어 갑니다 |
| "기타가 아니라 깃허브야" | 잘못 들은 말을 기억해 다음부터 바로잡습니다 |

| 손짓 | 동작 |
|---|---|
| 화면 아래의 마이크 버튼 | 마이크를 켜거나 음소거합니다. 켜 두면 계속 듣고 대화합니다. 앱은 음소거로 시작합니다 |
| 음소거일 때 화면을 누르고 있기 | 누르고 있는 동안만 듣습니다. 화면 테두리가 빛나면 말하고, 손을 떼면 답합니다 |
| 마이크 옆의 스피커 버튼 | 벨로디 목소리를 언제 낼지 고릅니다. 상시, 헤드셋만(블루투스 헤드셋에서만), 뮤트 순서로 바뀝니다. 음악과 영상의 소리는 그대로입니다. 앱은 상시로 시작하고, 고른 것은 다시 열어도 유지됩니다. 헤드셋이 빠지는 순간에는 휴대폰에서 아주 짧게 들릴 수 있으니, 아무 소리도 나면 안 되는 곳에서는 뮤트를 고릅니다 |
| 벨로디 답이 글로 떠 있을 때 누르기 | 목소리가 들리지 않을 때 뜨는 글을 치웁니다. 밀면 앞부분을 읽을 수 있고, 다 읽을 만한 시간이 지나면 저절로 사라집니다 |
| 벨로디 탭 | 음소거일 때 하던 답을 멈춥니다 |
| 제안된 질문이나 선택지 탭 | 그 말을 보스가 한 것으로 처리합니다 |
| 벨로디가 물은 질문의 버튼 탭 | 그 질문에 답합니다. 노래나 영상이 나오는 동안 허락은 버튼으로만 하고, 거절은 말로도 할 수 있습니다 |
| 버튼이 떠 있을 때 “벨로디, 승인”이라고 말하기 | 승인 질문의 첫 번째 버튼(네, 바로 적용, 지금 업데이트 등)을 누른 것과 같습니다. 이름 없이 “승인”만 말하거나, 노래나 영상이 나오는 동안이거나, 다른 사람에게 말을 건 직후에는 누른 것으로 치지 않습니다 |
| 뒤로 가기 | 답을 거두고 벨로디만 남깁니다 |
| 톱니바퀴 | 서버 주소와 토큰, 모델, 회사 계정 연결, 화면 켜짐 유지, 앱 업데이트 |

마이크가 켜져 있을 때 "그만하자"라고 하면 대화를 끝내고 음소거로 돌아갑니다.

## 구조

```mermaid
flowchart LR
  subgraph phone[Fold8 앱]
    native[네이티브\n마이크 · 스피커 · 음악 재생]
    page[스테이지 웹 화면]
  end
  native <-- WebSocket 8121 --> gw[게이트웨이\nvoice_gateway.py]
  page <-- WebSocket 8122 --> stage[스테이지 서버\nstage/director.py]
  native <-- 화면 신호 --> page
  gw <-- 요청과 사실 --> stage
  gw -. 지정할 때만 .-> haru[Haru\n전이중 음성 모델]
  gw --> stt[전사 8130]
  gw --> tts[보고 음성 18765]
  stage --> llm[언어 모델\nOpenCodeX 10100]
  gw --> llm
  stage --> paint[그림\nComfyUI 8188]
  stage --> solids[3D 만들기\nComfyUI 8189]
  stage --> song[노래 모델\nacemusic]
```

- **폰**은 소리와 화면만 맡습니다. 듣기, 판단, 조사, 그리기, 기억은 모두 워크스테이션에서 합니다.
- **게이트웨이**는 말을 알아듣고 무엇을 할지 정합니다. 화면이 필요하면 스테이지 서버에 요청하고, 찾은 사실을 돌려받아 같은 내용을 말합니다.
- **스테이지 서버**는 사실을 찾고, 언어 모델이 쓰는 화면 조각을 폰으로 흘려보냅니다. 그림, 3D, 노래도 여기서 주문합니다.
- GPU 0은 그림·노래 모델과 답변을 쓰는 텍스트 모델이 씁니다. 음성 인식은 GPU 1에 둡니다. GPU 0에 두면 텍스트 모델이 바쁠 때 인식이 3배 느려집니다.

## 실행하기

### 1. 워크스테이션

```bash
deploy/install-services.sh              # 음성 쪽: 게이트웨이, 브리지, 전사 (설치하고 다시 시작)
tools/senses/install.sh                 # 소리와 기억 쪽: 모델 두 개와 성경 본문 (시작하지는 않음)
tools/stage/install.sh                  # 화면 쪽: 폴더, 글꼴, 서비스 파일 (시작하지는 않음)
tools/solids/install.sh                 # 그림을 3D로: 모델(10GB)과 서비스 파일 (시작하지는 않음)
systemctl --user enable --now velody-images velody-vectors velody-songs velody-stage velody-senses velody-solids velody-tidy.timer velody-growth.timer
python3 tools/stage/health.py           # 모든 부분이 답하는지 한눈에 확인
```

| 서비스 | 주소 | 하는 일 |
|---|---|---|
| `velody-gateway` | `0.0.0.0:8121` | 폰과의 음성 연결 |
| `velody-stage` | `0.0.0.0:8122` | 생성 화면 |
| `velody-bridge` | `0.0.0.0:8120` | 상태 확인, 음악 파일 |
| `velody-stt` | `127.0.0.1:8130` | 음성 전사 (faster-whisper) |
| `velody-senses` | `127.0.0.1:8131` | 어떤 소리인지 가려내기(PE-A-Frame), 글의 뜻 비교(EmbeddingGemma 2) |
| `velody-images` | `127.0.0.1:8188` | 그림(FLUX.2-klein-4B)과 오려낸 그림. ComfyUI |
| `velody-vectors` | `127.0.0.1:8192` | 그림을 부분마다 움직이는 삽화로 (SAM 3.1) |
| `velody-solids` | `127.0.0.1:8189` | 그림 속 물건을 3D로 (Pixal3D, 두 번째 ComfyUI) |
| `velody-songs` | `127.0.0.1:23765` | 노래 모델 |

보고용 TTS(`tts-serve`, `127.0.0.1:18765`)와 언어 모델 연결(OpenCodeX, `127.0.0.1:10100`)은 저장소 밖에서 관리합니다. 화면 쪽에는 `ffmpeg`, `yt-dlp`, `uv`, `omp`, `acemusic`, `pdftoppm`(poppler-utils) 명령도 필요합니다. 기록은 `journalctl --user -u velody-stage -f`처럼 봅니다.

노래는 `yt-dlp`가 유튜브에서 받아 옵니다. 유튜브가 이 컴퓨터를 로봇으로 의심하면 노래를 주지 않습니다("Sign in to confirm you're not a bot"). 2026-12-25에는 밤새 안무를 배운 뒤 두 시간 동안 그랬고, 아침에 부른 노래가 나오지 않았습니다. 지금은 유튜브가 거절하면 그날 밤의 학습이 멈추고, 학습이 끝나는 시각(7시) 두 시간 전부터는 유튜브에 아무것도 묻지 않습니다.

거절하는 동안에는 유튜브에 로그인한 쿠키로 노래를 받아 옵니다. 쿠키는 두 곳에서 오고, 최근에 쓰인 파일을 먼저 씁니다.

- **맥의 브라우저**: 가지고 있는 쿠키로도 거절되면 맥의 ego lite 브라우저에서 유튜브 쿠키를 새로 가져와 `~/.config/velody/youtube-cookies-mac.txt`에 둡니다. 맥이 켜져 있고, 그 브라우저가 유튜브에 로그인되어 있고, `ego://flags/#allow-ego-node-cdp-cookie-reads`가 켜져 있어야 합니다. 맥에는 5분에 한 번까지만 묻습니다. 스크립트를 맥에서 실행하는 명령은 `ego-browser`이고, `VELODY_EGO_BROWSER`로 바꿀 수 있습니다.
- **직접 내보낸 파일**: `~/.config/velody/youtube-cookies.txt`에 둡니다. `VELODY_YOUTUBE_COOKIES`로 다른 곳을 정할 수 있습니다. 파일은 Netscape 형식이어야 하고, [yt-dlp 안내](https://github.com/yt-dlp/yt-dlp/wiki/FAQ#how-do-i-pass-cookies-to-yt-dlp)대로 내보냅니다. 맥에서 가져온 쿠키는 이 파일을 덮어쓰지 않습니다.

벨로디는 유튜브가 거절할 때만 이 계정으로 받아 오고, 밤의 안무 학습은 쓰지 않습니다. yt-dlp는 이렇게 쓴 계정이 막힐 수 있다고 밝히고 있으니, 노래를 받는 데만 쓸 계정을 따로 만들어 두는 것이 안전합니다.

게이트웨이의 선택 설정(서비스 환경변수):

- `VELODY_HARU_WS`: 전이중 음성 모델 Haru 서버의 주소. 없으면 마음 모델이 답하고 TTS가 말합니다.
- `VELODY_RAON_URL`: 로컬 Raon 서버의 `/v1/chat/completions` 주소. 지정하면 빠른 답을 Raon이 쓰고, 생각이 필요한 답과 Raon이 실패한 답은 마음 모델이 씁니다. 기본은 꺼짐(#198).

### 2. 폰

앱을 설치하고 설정에서 서버 주소와 토큰을 넣습니다. 토큰은 워크스테이션의 `~/.config/velody/gateway.token`에 있습니다. adb로 한 번에 넣을 수도 있습니다.

```bash
adb shell am start -n io.github.yhzion.velody/.MainActivity \
  --es host 100.97.34.29 --es token "$(cat ~/.config/velody/gateway.token)"
```

토큰은 모든 기기에 필요합니다. 같은 테일스케일넷에 있어도 마찬가지입니다. 다만 폰의 주소를 워크스테이션에 적어 두면 그 폰만은 토큰을 비워 둬도 됩니다. `tailscale status`에서 폰의 주소(`100.`으로 시작)를 찾아 `~/.config/velody/trusted-nets`에 적고, 두 서비스를 다시 시작합니다.

```bash
tailscale status
echo "<폰의 주소>" > ~/.config/velody/trusted-nets
chmod 600 ~/.config/velody/trusted-nets
systemctl --user restart velody-gateway velody-stage
```

- 한 줄에 주소나 망을 하나씩 적습니다. 주소 하나는 기기 하나를 뜻합니다. 빈 줄과 `#` 뒤의 설명은 읽지 않습니다.
- 읽을 수 없는 줄이 있거나 다른 사용자가 고칠 수 있는 파일이면 두 서비스가 시작하지 않습니다. 이유는 `journalctl --user -u velody-gateway`에 나옵니다.
- 앱의 서버 주소도 이름이 아니라 IP 주소여야 합니다. 이름으로 부르면 화면은 토큰을 요구합니다.
- 폰을 바꾸거나 테일스케일에 다시 등록하면 주소가 바뀌고, 토큰을 비워 둔 폰은 접속하지 못합니다. 파일의 주소를 고치고 두 서비스를 다시 시작하거나, 앱 설정에 토큰을 넣습니다. 옛 주소는 지웁니다.
- 적어 둔 폰에서 연 다른 웹 페이지는 토큰 없이 들어오지 못하고, 화면의 그림이나 파일을 가져다 쓰지도 못합니다.
- 보관함은 적어 둔 폰에서도 토큰이 있어야 열립니다. 대화와 화면, 대화 지원 기록은 토큰 없이 되지만, 보관함 화면과 저장된 문서는 앱 설정에 토큰이 있을 때만 보입니다.

### 3. 폰 없이 화면만

스테이지 서버를 다른 포트로 띄우고 브라우저로 엽니다. 톱니바퀴 안의 입력란에 질문을 쓰거나 주소에 넣습니다.

```bash
CUE_PORT=8222 python3 backend/stage/director.py
# http://127.0.0.1:8222/?ask=해파리는+왜+빛나?
```

| 환경 변수 | 뜻 | 기본값 |
|---|---|---|
| `CUE_PORT` | 포트 | `8122` |
| `CUE_MODEL` | 화면과 노래 장면을 만드는 모델. 정해 두면 앱에서 고른 모델보다 먼저 씁니다 | 없음(앱에서 고른 모델) |
| `CUE_URL` | 폰이 쓰는 서버 주소. 유튜브 재생 허용 여부를 이 주소로 확인합니다 | 이 워크스테이션의 Tailscale 주소 |
| `CUE_DATA` | 글꼴, 재료, 녹화를 두는 폴더 | `~/.local/share/velody/stage` |
| `VELODY_TRUSTED_NETS` | 토큰 없이 들어오는 기기의 주소나 망을 쉼표로 적습니다. 정해 두면 `trusted-nets` 파일을 읽지 않고, 비워 두면 아무도 믿지 않습니다. 게이트웨이도 같은 이름을 씁니다 | 없음(`~/.config/velody/trusted-nets`) |

모든 답은 `~/.local/share/velody/stage/recordings`에 녹화됩니다. 녹화를 다시 틀면 모델을 부르지 않고 화면을 시험할 수 있습니다. 이때 조각은 원래 간격 없이 한꺼번에 도착합니다.

```
http://127.0.0.1:8222/?replay=media/recordings/<파일 이름>.jsonl
```

### 4. 폰 없이 목소리만

```bash
cd backend
python3 phone_sim.py --mode tap --say question.wav --listen 15   # 24kHz 16-bit mono WAV
python3 phone_sim.py --inject "오늘 날씨 어때?"                   # 연결된 폰에서 말한 것처럼 입력
```

디버그 빌드에서는 폰 안의 오디오 경로까지 시험할 수 있습니다. 녹음 파일을 마이크 입력으로 넣고, 폰의 음성 트랙이 재생하는 내용을 파일로 받습니다(재생은 무음 처리).

```bash
P=io.github.yhzion.velody.debug
adb shell run-as $P mkdir -p files
adb shell "run-as $P sh -c 'cat > files/in.wav'" < question.wav
adb shell am start -S -n $P/io.github.yhzion.velody.LoopbackActivity \
  --es host HOST --es token TOKEN --es mic_file in.wav --es play_out out.pcm --es mode tap
adb shell "run-as $P cat files/out.pcm" > out.pcm                  # 24kHz 16-bit mono
```

`--es mode`는 `tap`(녹음이 끝날 때까지 화면을 누른 것으로 봅니다)과 `continuous`(마이크 켜기) 중 하나입니다.

## 코드 지도

| 위치 | 하는 일 |
|---|---|
| `app/` | 안드로이드 앱: 소리, 음악 재생, 스테이지 화면을 담는 창, 설정 |
| `backend/voice_gateway.py`, `haru_realtime.py` | 폰 연결, 발화 구분, 호출어와 종료어, Haru 대화 |
| `backend/handover.py` | 말이 이어질 수 있는 동안의 요청: 거두고 합치기, 일을 해도 되는 때 |
| `backend/answer.py` | 모델이 답의 틀을 고르고 자료를 청해 답 전체를 쓰는 한 번의 흐름, 문장마다 바로 말하기 |
| `backend/speech.py`, `skills/korean_wit.md` | 앞에 있는 사람들에게 하는 말: Haru의 시작, 찾은 자료로 쓴 다음 부분, 말해도 되는지 확인. 한국어 재치와 요즘 표현 |
| `backend/actions.py` | 모델이 청할 수 있는 자료와 할 수 있는 일, 기다리는 질문 |
| `backend/consent.py`, `phrases.py` | 보스가 직접 한 지시와 승낙인지 한곳에서 판정하는 규칙, 호출어와 말 다듬기 |
| `backend/protocol.py` | 폰과 게이트웨이 사이의 메시지 |
| `backend/roles.py`, `model_roles.json`, `model_choice.py` | 역할별 모델과 대체 순서, 보스가 고른 모델 |
| `backend/memory.py` | 대화 기록, 사실, 교정 사전, 말투 (SQLite) |
| `backend/agent_jobs.py`, `agent_system_prompt.md`, `agent_private_prompt.md` | 보스의 비서 에이전트: 일마다 따로 도는 실행, 할 일의 규칙 |
| `backend/agent_box.py`, `agent_inside.py`, `agent_tools.mjs` | 에이전트가 일하는 닫힌 상자(bubblewrap)와 거기서 밖으로 나가는 하나뿐인 길. 메일이나 일정을 읽는 일은 다른 일과 겹치지 않게 혼자 돌린다 |
| `backend/agent_reach.py`, `agent_acts.py` | 상자 밖에서 볼 수 있는 것, 상자가 제안하면 게이트웨이가 굳혀 두고 버튼을 받은 뒤 대신 하는 일 |
| `backend/remote_phone.py` | 에이전트가 adb로 폰을 보고 누르는 단계. 다시 물어야 하는 단계인지는 폰의 화면에 적힌 것으로 정한다 |
| `backend/agent_explain.py` | 여쭐 것에 명령이나 코드가 있으면 그대로 보여 주지 않고 하는 일을 말로 풀기. 풀지 못하면 여쭙지 않는다 |
| `backend/means.py` | 에이전트가 쓸 수 있는 것의 목록(하나 더하려면 여기에 적기), 보스가 허용한 것 |
| `backend/private_read.py`, `google_read.py` | 메일과 일정을 읽는 일이 청할 수 있는 것. 구글과 회사 계정에 같은 뜻으로 묻고, 어느 계정의 것인지 적는다 |
| `backend/calendars.py`, `mails.py` | 두 계정의 일정과 메일을 바꾸는 일: 버튼을 받은 제안만 실행하고, 읽은 적 있는 항목만 가리킨다 |
| `backend/company.py`, `microsoft.py`, `company_read.py` | 회사 메일과 일정을 읽는 두 길: 직접 로그인(Graph), 보스의 Claude에 연결된 Microsoft 365. 읽기는 앞의 것이 되면 뒤의 것을 쓰지 않고, 바꾸기와 구글 계정은 `company_read.py`의 커넥터 실행만 쓴다 |
| `backend/connectors.py` | 앱 설정에 보이는 연결의 목록(하나 더하려면 여기에 적기)과 그 상태 |
| `backend/company_calendar.py` | 회사 일정에서 제목, 장소, 시간만 가져와 하루씩 말하기. 연결된 계정이 없으면 Outlook이 게시한 일정(ICS)을 읽는다 |
| `backend/rex_observer.py`, `context_monitor.py`, `dev_loop.py` | 작업 세션 관찰, 음성 개발 루프 |
| `backend/dev_review.py` | 만든 변경을 보스께 여쭙기 전에 온프레미스 모델 검토자 2명이 결함을 찾아보기. 합격 판정은 하지 않고, 찾은 내용은 이 컴퓨터에만 남습니다 |
| `backend/coordinator.py` | 코디네이터: 새 요청을 하던 작업에 더할지 새로 만들지 정하고, 미결정 작업을 모으기 |
| `backend/pr_refresh.py` | 열린 PR이 버전 번호와 변경 기록에서만 충돌하면 모델 없이 main을 합치기. 코드가 충돌하면 손대지 않는다 |
| `backend/stage/director.py`, `streams.py`, `prompts.py`, `cues.py` | 화면을 쓰는 스트림, 프롬프트, 조각 해석, 서버 |
| `backend/stage/lookup.py`, `finder.py` | 사실, 사진, 영상, 3D 자료 찾기 |
| `backend/stage/maps.py` | 위치를 표시한 실제 지도 |
| `backend/navigation.py`, `backend/stage/web/nav.js`, `backend/stage/basemap.py` | 길 안내: 경로와 회전 안내, 3D 지도 화면, 지도 조각 가져오기 |
| `tools/eyes/`, `backend/stage/eyes.py`, `backend/stage/web/reality.js` | 길 안내의 카메라: 차·사람·신호·차선을 찾아 3D로 세우기 |
| `backend/stage/charts.py` | 찾은 수치로만 그리는 차트. 모델이 그린 가짜 차트는 걸러 낸다 |
| `backend/stage/painter.py`, `vectors.py` | 그림, 벡터 그림 만들기 |
| `backend/stage/solids.py` | 사진이나 오려낸 그림 속 물건을 3D로 만들기 |
| `backend/stage/songs.py`, `performance.py`, `analyze.py`, `align.py` | 노래 쓰기와 녹음, 박자 분석, 공연 |
| `backend/stage/taste.py`, `palate.py` | 노래의 소리로 장르, 분위기, 춤추기 좋은 정도, 목소리 알아내기 |
| `backend/stage/foresight.py` | 물어보기 전에 준비하기 |
| `backend/stage/web/` | 폰에서 도는 스테이지: 조각 공연(`stage.js`), 벨로디(`velody.js`), 3D(`solids.js`) |
| `tools/stage/` | 설치, 상태 확인, 화면 검사 도구 |

## 모델과 기억

- 설정의 "언어 모델"에서 열네 가지 역할마다 모델을 고를 수 있습니다. 대화와 판단, 빠른 판단, 화면 만들기, 선생님 설명, 사람들 앞에서 하는 말, 그림과 영상 보기, 대화 지원, 대화 지원 카드, 대화 요약, 노래 장면, 안무, 가사 번역, 맡긴 일, 앱 고치기입니다. 기본은 Bunker Flash입니다. 선생님 설명과 사람들 앞에서 하는 말은 Claude Opus 5.6, 대화 지원과 대화 요약은 이 컴퓨터의 글리머, 대화 지원 카드는 Claude Sonnet 5.6이 기본입니다. 고른 모델은 그 역할로 한 번 시켜 보고 해낼 때만 바뀝니다. 노래 장면은 다음에 트는 노래부터 바뀝니다. 역할의 이름, 기본 모델, 조건은 `backend/model_choice.py`의 `ROLES`에 있고, 앱은 서버가 보내는 목록을 그대로 보여 줍니다.
- 고른 모델이 실패하면 예비 모델로 넘어갑니다. 대화는 `backend/model_roles.json`에, 다른 역할은 `ROLES`에 적혀 있습니다. 선생님 설명과 앱 고치기는 고른 모델 하나가 맡습니다. 선생님 설명은 그 모델이 답하지 않으면 지금은 준비할 수 없다고 말합니다.
- 대화와 기억은 워크스테이션의 `~/.local/share/velody/memory.db`에 저장합니다. 잘못 들은 말을 바로잡으면 다음 전사부터 적용됩니다.

## 빌드와 테스트

```bash
./gradlew :app:testDebugUnitTest :app:assembleDebug
python3 backend/tests/run.py
```

디버그 빌드는 `io.github.yhzion.velody.debug`로 설치되어 정식 빌드와 나란히 쓸 수 있습니다.

버전은 [Semantic Versioning 2.0.0](https://semver.org/)을 따르며 `gradle.properties`의 `VELODY_VERSION_NAME`에 있습니다. 릴리즈 태그는 `vMAJOR.MINOR.PATCH`이고, CI가 태그와 버전이 같은지 확인합니다.

## 정식 릴리즈 (CI)

릴리즈는 GitHub Actions의 셀프호스티드 러너에서 빌드합니다.

1. `gradle.properties`의 `VELODY_VERSION_NAME`, `VELODY_VERSION_CODE`를 올립니다.
2. `CHANGELOG.md`에 변경 요약을 추가합니다.
3. 커밋 후 태그를 만들고 밀어 올립니다.

```bash
git tag -a v1.0.0 -m "Velody v1.0.0"
git push origin v1.0.0
```

- `.github/workflows/ci.yml`: PR과 `main` 푸시마다 백엔드·안드로이드 단위 테스트와 디버그 빌드를 실행합니다.
- `.github/workflows/release.yml`: 태그 검증, 단위 테스트, 서명 APK 빌드와 서명 검증, `velody-update.json` 생성, GitHub Release 업로드를 수행합니다.

앱은 `velody-update.json`으로 새 버전을 확인하고, SHA-256을 검증한 뒤 설치 화면을 엽니다. 음성 개발 루프가 릴리즈를 마치면 "새 버전을 지금 받을까요?"라고 묻고, 버튼을 누르면 같은 경로로 설치합니다.

필요한 저장소 시크릿:

| 이름 | 내용 |
|---|---|
| `VELODY_KEYSTORE_BASE64` | 릴리즈 `.jks` 파일의 base64 |
| `VELODY_KEYSTORE_PASSWORD` | 키스토어 비밀번호 |
| `VELODY_KEY_ALIAS` | 키 별칭 (예: `velody`) |
| `VELODY_KEY_PASSWORD` | 키 비밀번호 |

키스토어와 비밀번호는 저장소에 커밋하지 않습니다.

## 셀프호스티드 러너

이 워크스테이션의 러너 라벨은 `velody`입니다. 워크플로는 `[self-hosted, linux, x64, velody]`에서 실행됩니다.

```bash
gh api repos/yhzion/velody-android/actions/runners --jq '.runners[] | "\(.name) \(.status)"'
systemctl --user status actions-runner-velody.service
```

## 솔직한 한계

**기다리는 시간**

- 말을 마친 뒤 요청을 처리하기 시작하기까지 약 0.7초, 무엇을 할지 모델이 정하기까지 약 1.2초, 첫 말이 들리기까지 약 2.4초 걸립니다(중앙값, 음성 인식에 0.2초가 걸린다고 보고 잰 값). 지시는 말이 더 이어지지 않는지 보고 나서 실행하므로 빨라도 1.7초쯤 걸립니다. 모델이 오래 생각하면 첫 말까지 5초를 넘기도 합니다.
- 말하다가 1.4초 넘게 쉬면 앞뒤를 따로 처리할 수 있습니다. 쉬는 동안 "어"나 "음" 하거나 기침을 하면 그때부터 다시 기다립니다. 다른 말 없이는 두 번까지만 그렇게 합니다.
- 자료가 준비된 뒤 답이 처음 보이기까지 보통 3초, 화면이 완성되기까지 26초쯤 걸립니다. 녹화한 답 8개의 중앙값입니다.
- 자료 찾기는 그보다 먼저 일어납니다. 대부분 1~9초였지만, 실시간 웹 검색이 필요한 환율 질문은 22초가 걸렸습니다.
- 새 노래는 요청부터 첫 소절까지 51초 걸렸습니다. 한 번 잰 값입니다.

**화면의 품질**

- 화면을 매번 새로 만들기 때문에 같은 질문도 매번 다르게 보입니다. 가끔 글자가 배경에 묻히거나 배치가 어색할 수 있습니다.
- 조회한 자료만 쓰도록 지시하지만, 모델이 틀릴 가능성은 남습니다. 중요한 숫자는 함께 표시되는 출처를 확인하세요.
- 그림은 상상으로 만든 것입니다. 실제 모습은 사진, 영상, 3D 자료로만 보여 줍니다.
- 사진 한 장으로 만든 3D는 보이지 않는 뒷면을 AI가 추정합니다. 화면의 출처 줄에 그렇게 적습니다.
- 더 작은 모델을 고르면 빠르거나 저렴할 수 있지만 화면의 완성도가 떨어질 수 있습니다.

**필요한 환경**

- 워크스테이션이 켜져 있고 폰과 연결되어 있어야 합니다. 폰만으로는 대화도 화면 생성도 되지 않습니다.
- 96GB GPU 두 장이 있는 워크스테이션 한 대와 보스 한 사람을 기준으로 만들었습니다. 더 작은 장비에서는 시험하지 않았습니다.
- 질문과 조회한 자료(연결했다면 회사 일정의 제목, 장소, 시간과 읽어 달라고 한 메일도)는 고른 언어 모델의 제공사로 전송됩니다. 회사 계정을 Claude를 통해 읽거나 바꾸고 구글 계정을 쓰면 Anthropic도 거칩니다. 음성 인식과 음성 대화는 워크스테이션 안에서 처리합니다.
- 서버 연결은 암호화되지 않은 HTTP입니다. Tailscale 같은 사설망 안에서만 쓰고 포트를 인터넷에 열지 마세요.

**음성**

- 마이크를 켜 두면 배터리를 계속 소모합니다. 음소거하면 마이크를 닫습니다. 다만 벨로디가 답하는 동안에는 휴대폰의 마이크 표시가 켜져 있을 수 있고, 그때 소리는 휴대폰 밖으로 나가지 않습니다.
- 음소거한 채 앱을 벗어나면 Android가 앱을 멈출 수 있습니다. 그동안 끝난 일의 보고는 앱으로 돌아온 뒤에 들리고, 30분이 지난 것은 들리지 않을 수 있습니다.
- 화자를 구별하지 않습니다. 마이크가 켜져 있는 동안에는 주변 사람의 말도 요청으로 들릴 수 있습니다.
- Haru는 동시에 두 세션까지 받습니다. 그보다 많으면 나중 세션은 대화 없이 음성 보고만 듣습니다.
- 폰의 재생 기준 에코 제거가 쓰이지 않을 때는, 벨로디가 말한 뒤 1초 안에 끝난 말을 자기 목소리의 되울림으로 보고 버립니다. 그때 끼어든 말은 들리지 않습니다. 벨로디가 보스의 마지막 말에 거의 바로 대답하기 시작하면(0.2초 안에) 마지막 말 끝의 한 프레임이 멈춘 뒤의 것으로 판정되지 못해 그 말이 버려질 수 있습니다. 재생 기준이 쓰이는 동안에는 이 규칙이 없습니다.
- 대화가 열려 있는 동안 폰은 통화 음성 모드를 유지합니다. 스피커로 듣고 있을 때는 그 안에서 녹음을 거부하는 음성 키보드(Typeless)를 시작할 수 없습니다.
- 앱 업데이트는 Android 설치 확인 화면에서 직접 눌러야 끝납니다.
