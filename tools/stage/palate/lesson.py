# /// script
# requires-python = ">=3.12"
# dependencies = ["onnxruntime==1.32.0", "numpy", "scikit-learn==1.10.0"]
# ///
"""Teaches Velody's palate the genres of the stage: writes backend/stage/palate_genres.npz.

  uv run tools/stage/palate/lesson.py [FOLDER]     half an hour for the first time; FOLDER keeps the previews

It learns from the 30 s previews of Apple's catalogue: what is found for the names of a genre and its artists, as far as the release has one of
the fitting genres there. Nobody who is in songs.json is among them: those are the songs by which it is judged. MAEST hears them (backend/stage/palate.py); what is learnt is one straight step from what it
understands to the keys. Prints how often it is right about artists whom it has not heard, fold by fold.
"""
from __future__ import annotations

import json
import re
import sys
import time
import urllib.parse
import urllib.request
from collections import Counter
from pathlib import Path

import numpy as np

HERE = Path(__file__).resolve().parent
STAGE = HERE.parents[2] / "backend/stage"
sys.path.insert(0, str(STAGE))

import palate

EACH = 45  # recordings of a genre
OF_ONE = 3  # of the same artist
PAUSE_S = 3.2  # the catalogue answers twenty times a minute
FIRM = 0.001  # how freely the step may follow single recordings: the inverse of the regularisation
LESSONS = {  # key: (what is searched for, the genres of the catalogue that count for it)
    "kpop": (["k-pop girl group", "k-pop boy group", "itzy", "stray kids", "red velvet", "EXO", "SHINee", "TXT tomorrow x together", "le sserafim",
             "ENHYPEN", "NMIXX", "STAYC", "KARA mister", "INFINITE", "APINK", "MAMAMOO", "NCT 127", "(G)I-DLE", "ATEEZ", "T-ARA"],
            ["K-Pop"]),
    "ballad": (["SG워너비", "VIBE 바이브 그 남자", "이승철", "조성모", "김동률", "성시경 duet", "이수 엠씨더맥스", "허각", "케이윌", "먼데이키즈", "포맨 못해", "노을 전부 너였다", "박정현 꿈에", "정승환",
               "벤 열애중", "린 사랑했잖아", "나얼", "이승기 내 여자라니까", "황치열", "임재범", "김연우 이별택시", "이적 다행이다", "이은미 애인있어요", "에일리 첫눈처럼", "길구봉구"],
              ["K-Pop", "Korean Ballad", "R&B/Soul", "Pop"]),
    "trot": (["트로트", "trot", "트로트 메들리", "남진", "김수희", "송대관", "현숙", "조항조", "김용임", "금잔디", "정동원", "이찬원", "장민호", "김희재", "박현빈", "오승근 내 나이가 어때서", "신유 시계바늘",
             "나훈아 cover", "enka", "演歌", "美空ひばり", "氷川きよし", "石川さゆり", "北島三郎"],
            ["Trot", "Enka", "Kayokyoku", "Korean"]),
    "gugak": (["국악", "가야금 산조", "판소리", "경기민요", "거문고 산조", "해금", "대금 산조", "시나위", "정가 시조", "남도민요", "사물놀이", "종묘제례악", "아쟁", "태평소", "Korean Classical",
              "gayageum", "haegeum", "pansori"],
             ["Korean Classical", "Korean Trad Song", "Korean Trad Instrumental"]),
    "citypop": (["city pop", "シティポップ", "角松敏生", "菊池桃子", "亜蘭知子", "杉山清貴", "門あさ美", "佐藤博", "八神純子", "間宮貴子", "naomi akimoto", "junko ohashi", "1986オメガトライブ",
                "hitomitoi", "Tomoko Aran"],
               ["J-Pop", "City Pop", "Pop", "R&B/Soul", "Kayokyoku"]),
    "jpop": (["j-pop", "back number", "Mrs. GREEN APPLE", "aiko", "いきものがかり", "Vaundy", "スピッツ", "ZARD", "Perfume", "King Gnu", "星野源", "Aimer", "嵐",
             "AKB48", "Eve", "RADWIMPS", "MISIA", "ゆず"],
            ["J-Pop"]),
    "pop": (["pop hits", "britney spears", "justin bieber", "selena gomez", "one direction", "sabrina carpenter", "miley cyrus", "p!nk", "maroon 5",
            "shawn mendes", "charlie puth", "meghan trainor", "kelly clarkson", "backstreet boys"],
           ["Pop"]),
    "rock": (["classic rock", "hard rock", "AC/DC", "the rolling stones", "the who", "aerosmith", "deep purple", "foo fighters", "pearl jam",
             "bon jovi", "van halen", "journey", "soundgarden", "N.EX.T", "노브레인"],
            ["Rock", "Hard Rock", "Arena Rock"]),
    "metal": (["heavy metal", "thrash metal", "death metal", "judas priest", "pantera", "anthrax", "sepultura", "in flames", "lamb of god",
              "helloween", "children of bodom", "gojira"],
             ["Metal", "Heavy Metal", "Death Metal/Black Metal"]),
    "punk": (["punk", "punk rock", "hardcore punk", "nofx", "bad religion", "rancid", "the offspring", "misfits", "dead kennedys", "buzzcocks",
             "pennywise", "sum 41"],
            ["Punk"]),
    "indie": (["indie rock", "indie pop", "the shins", "modest mouse", "mac demarco", "vampire weekend", "alvvays", "real estate", "pavement",
              "interpol", "한국 인디 밴드", "언니네 이발관", "쏜애플", "실리카겔", "Korean Indie"],
             ["Alternative", "Indie Rock", "Indie Pop", "Korean Indie", "College Rock"]),
    "folk": (["folk", "contemporary folk", "traditional folk", "joni mitchell", "leonard cohen", "john denver", "peter paul and mary", "iron & wine",
             "gordon lightfoot", "townes van zandt", "해바라기 사랑으로", "동물원 거리에서", "안치환", "조동진", "김민기", "양병집", "Korean Folk-Pop"],
            ["Folk", "Singer/Songwriter", "Contemporary Folk", "Traditional Folk", "Alternative Folk", "Folk-Rock", "Korean Folk-Pop", "K-Pop"]),
    "country": (["country", "honky tonk", "george strait", "alan jackson", "carrie underwood", "hank williams", "patsy cline", "blake shelton",
                "tim mcgraw", "zach bryan"],
               ["Country", "Contemporary Country", "Honky Tonk", "Traditional Country", "Outlaw Country", "Urban Cowboy"]),
    "hiphop": (["hip hop", "rap", "jay-z", "kanye west", "notorious b.i.g.", "a tribe called quest", "travis scott", "j. cole", "wu-tang clan",
               "한국 힙합", "빈지노", "도끼 dok2", "비와이", "버벌진트"],
              ["Hip-Hop/Rap", "Hip-Hop", "Rap", "Hardcore Rap", "Alternative Rap", "Korean Hip-Hop"]),
    "rnb": (["r&b", "soul", "neo-soul", "mary j. blige", "brandy", "erykah badu", "d'angelo", "aretha franklin", "al green", "beyonce", "frank ocean",
            "boyz ii men"],
           ["R&B/Soul", "Soul", "Contemporary R&B", "Neo-Soul"]),
    "funk": (["funk", "disco", "kool & the gang", "donna summer", "sly & the family stone", "kc and the sunshine band", "the trammps", "rick james",
             "ohio players", "sister sledge", "village people"],
            ["R&B/Soul", "Funk", "Disco", "Dance", "Pop"]),
    "edm": (["house music", "techno", "trance", "dubstep", "drum and bass", "tiesto", "armin van buuren", "swedish house mafia", "carl cox",
            "calvin harris", "excision", "paul van dyk"],
           ["Dance", "Electronic", "House", "Techno", "Trance", "Dubstep", "Jungle/Drum'n'bass"]),
    "synthwave": (["synthwave", "outrun synthwave", "retrowave", "carpenter brut", "dance with the dead", "mitch murder", "com truise", "lazerhawk",
                  "miami nights 1984", "nina synthwave", "essenger"],
                 ["Electronic", "Dance", "Alternative", "Synthwave", "Pop"]),
    "ambient": (["ambient", "drone ambient", "lofi hip hop beats", "steve roach", "tim hecker", "robert rich", "loscil", "marconi union", "biosphere",
                "lofi study"],
               ["Ambient", "New Age", "Electronic", "Lo-Fi", "Hip-Hop/Rap", "Instrumental"]),
    "jazz": (["jazz", "bebop", "hard bop", "thelonious monk", "charlie parker", "herbie hancock", "chet baker", "art blakey", "oscar peterson",
             "sarah vaughan", "count basie"],
            ["Jazz", "Bop", "Hard Bop", "Vocal Jazz", "Mainstream Jazz", "Big Band", "Cool Jazz"]),
    "blues": (["blues", "chicago blues", "delta blues", "howlin' wolf", "albert king", "freddie king", "elmore james", "t-bone walker",
              "joe bonamassa", "lightnin' hopkins"],
             ["Blues", "Chicago Blues", "Delta Blues", "Electric Blues", "Country Blues", "Acoustic Blues", "Contemporary Blues"]),
    "classical": (["classical piano", "string quartet", "symphony", "baroque concerto", "chopin nocturne", "tchaikovsky", "opera aria", "schubert",
                  "brahms", "violin concerto"],
                 ["Classical", "Orchestral", "Chamber Music", "Baroque Era", "Romantic Era", "Opera", "Piano", "Classical Era", "Solo Instrumental"]),
    "latin": (["salsa", "bachata", "reggaeton", "cumbia", "merengue", "samba", "bolero", "shakira", "daddy yankee", "hector lavoe", "aventura",
              "tito puente"],
             ["Latin", "Salsa y Tropical", "Urbano latino", "Pop Latino", "Música tropical", "Música Mexicana", "Brazilian", "Samba", "Latin Urban"]),
    "reggae": (["reggae", "roots reggae", "dancehall", "ska", "burning spear", "gregory isaacs", "dennis brown", "shaggy", "damian marley",
               "desmond dekker"],
              ["Reggae", "Roots Reggae", "Modern Dancehall", "Dub", "Ska", "Lovers Rock"]),
    "children": (["children's music", "nursery rhymes", "kids songs", "동요 모음", "어린이 동요", "아기 동요", "창작동요", "주니토니", "童謡", "disney kids sing along",
                 "the wiggles"],
                ["Children's Music", "Lullabies", "Sing-Along", "Stories"])}


def bare(name: str) -> str:
    return re.sub(r"[\W_]", "", name.lower())


JUDGED = [bare(name) for name in json.loads((HERE / "songs.json").read_text())["artists"]]


def judged(artist: str) -> bool:
    return any(name == bare(artist) or len(name) > 4 and name in bare(artist) for name in JUDGED)


def search(term: str) -> list[dict]:
    time.sleep(PAUSE_S)
    q = {"term": term, "entity": "song", "limit": 200, "lang": "en_us", "country": "jp" if re.search("[ぁ-ヿ一-鿿]", term) else "us"}
    with urllib.request.urlopen("https://itunes.apple.com/search?" + urllib.parse.urlencode(q), timeout=30) as r:
        return json.load(r)["results"]


def collect(key: str, folder: Path) -> list[dict]:
    terms, names = LESSONS[key]
    found: dict[int, dict] = {}
    for term in terms:
        try:
            results = search(term)
        except OSError as why:
            print(f"{term}: {why}", file=sys.stderr)
            continue
        new = 0
        for song in results:
            by = Counter(s["artist"] for s in found.values())
            if (song["primaryGenreName"] not in names or not song.get("previewUrl") or song["trackId"] in found or judged(song["artistName"])
                    or by[song["artistName"]] >= OF_ONE):
                continue
            urllib.request.urlretrieve(song["previewUrl"], folder / f"{song['trackId']}.m4a")
            found[song["trackId"]] = {"id": song["trackId"], "artist": song["artistName"], "title": song["trackName"], "genre": song["primaryGenreName"]}
            new += 1
            if new >= max(3, EACH // len(terms) + 1):
                break
        if len(found) >= EACH * 1.5:
            break
    return list(found.values())


def main() -> None:
    from sklearn.linear_model import LogisticRegression
    from sklearn.model_selection import GroupKFold
    from sklearn.preprocessing import StandardScaler

    folder = Path(sys.argv[1] if len(sys.argv) > 1 else "previews")
    folder.mkdir(parents=True, exist_ok=True)
    register = folder / "lesson.json"
    songs = json.loads(register.read_text()) if register.is_file() else {}
    for key in LESSONS:
        if key not in songs:
            songs[key] = collect(key, folder)
            register.write_text(json.dumps(songs, ensure_ascii=False))
            print(key, len(songs[key]), flush=True)
    maest, sense, keys, artists = palate.network("maest"), [], [], []
    for key, recordings in songs.items():
        for song in recordings:
            rows = palate.spectrogram(palate.decode(str(folder / f"{song['id']}.m4a"), None))
            for start in (0, palate.LOOK - 1):  # both halves of the preview
                sense.append(maest.run(["sense"], {"mel": rows[None, start: start + palate.LOOK]})[0][0])
                keys.append(key)
                artists.append(bare(song["artist"]))
    x, y = np.stack(sense), np.array(keys)

    def learn(some: np.ndarray):
        scale = StandardScaler().fit(x[some])
        step = LogisticRegression(C=FIRM, max_iter=1000, class_weight="balanced").fit(scale.transform(x[some]), y[some])
        weight = step.coef_.T / scale.scale_[:, None]
        return step.classes_, weight, step.intercept_ - scale.mean_ @ weight

    hits = []
    for some, others in GroupKFold(5).split(x, y, artists):
        classes, weight, bias = learn(some)
        hits.append(np.mean(classes[(x[others] @ weight + bias).argmax(1)] == y[others]))
    print(f"{len(x)} halves of {len(x) // 2} previews; right about new artists:", " ".join(f"{h:.0%}" for h in hits))
    classes, weight, bias = learn(np.arange(len(x)))
    np.savez_compressed(STAGE / "palate_genres.npz", keys=classes, weight=weight.astype(np.float32), bias=bias.astype(np.float32))


if __name__ == "__main__":
    main()
