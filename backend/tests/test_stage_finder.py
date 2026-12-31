"""What the finder must never do: show a thing nobody checked, remember a failure as "there is none", or be led into the house."""
import html
import http.server
import io
import json
import logging
import os
import random
import sys
import tempfile
import threading
import time
import unittest
import urllib.parse
from pathlib import Path
from unittest import mock

from PIL import Image

BACKEND = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(BACKEND / "stage"), str(BACKEND)]
NOWHERE = tempfile.TemporaryDirectory(prefix="velody-finder-")
with mock.patch.dict(os.environ, {"HOME": NOWHERE.name, "CUE_DATA": NOWHERE.name}):
    import finder

MODEL = {"id": 1, "name": "Cheetah", "source": "Sketchfab", "url": "https://models.example/1.glb", "thumb": "https://models.example/1.jpg",
         "page": "https://models.example/1", "by": "somebody", "license": "CC BY", "bytes": 1000, "likes": 3, "tags": ""}


def picture(which: int = 0, size: tuple[int, int] = (640, 480)) -> Image.Image:
    """Soft patches of colour, another pattern for every number."""
    return Image.frombytes("RGB", (8, 6), random.Random(which).randbytes(144)).resize(size)


def encoded(image: Image.Image, kind: str = "JPEG") -> bytes:
    out = io.BytesIO()
    image.save(out, kind)
    return out.getvalue()


class FinderTest(unittest.TestCase):
    """Every test has empty folders of its own, never those of the workstation, and no program can be started."""

    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory(prefix="velody-finder-")
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        (self.folder / "materials").mkdir()
        self.put("MATERIALS", self.folder / "materials")
        self.put("FINDER", self.folder / "finder")
        self.put("searching", {})
        patch = mock.patch("subprocess.Popen", side_effect=FileNotFoundError("no programs in tests"))
        patch.start()
        self.addCleanup(patch.stop)
        logging.disable(logging.CRITICAL)
        self.addCleanup(logging.disable, logging.NOTSET)

    def put(self, name: str, double):
        patch = mock.patch.object(finder, name, double)
        patch.start()
        self.addCleanup(patch.stop)
        return double


class FetchTest(FinderTest):
    @classmethod
    def setUpClass(cls) -> None:
        class Site(http.server.BaseHTTPRequestHandler):
            def do_GET(self) -> None:
                self.server.asked.append(self.path)
                self.send_response(200)
                self.send_header("Content-Length", "5000")
                self.end_headers()
                for _ in range(20 if self.path == "/broken" else 50):
                    try:
                        self.wfile.write(b"x" * 100)
                    except OSError:
                        return
                    if self.path == "/slow":
                        time.sleep(0.05)

            def log_message(self, *_args) -> None:
                pass

        cls.site = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
        cls.site.asked = []
        cls.address = f"http://127.0.0.1:{cls.site.server_port}"
        threading.Thread(target=cls.site.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls) -> None:
        cls.site.shutdown()
        cls.site.server_close()

    def setUp(self) -> None:
        super().setUp()
        self.site.asked.clear()

    def outdoors(self) -> None:
        """Lets the test site pass for one on the public internet."""
        patch = mock.patch.object(finder.ipaddress, "ip_address", return_value=mock.Mock(is_global=True))
        patch.start()
        self.addCleanup(patch.stop)

    def test_a_strangers_link_does_not_reach_services_or_files_of_this_house(self) -> None:
        secret = self.folder / "gateway.token"
        secret.write_text("secret")
        for url in (self.address + "/admin", self.address.replace("127.0.0.1", "localhost"), secret.as_uri(), "ftp://127.0.0.1/x"):
            with self.subTest(url), self.assertRaises(OSError):
                finder.fetch(url, 2)
        self.assertEqual(self.site.asked, [])

    def test_a_file_comes_whole_or_not_at_all(self) -> None:
        self.outdoors()
        self.assertEqual(len(finder.fetch(self.address + "/", 2)), 5000)
        for path, limit in (("/", 1000), ("/broken", 10_000)):
            with self.subTest(path), self.assertRaises((ValueError, OSError)):
                finder.fetch(self.address + path, 2, limit)

    def test_a_trickling_server_does_not_hold_a_helper(self) -> None:
        self.outdoors()
        t0 = time.monotonic()
        with self.assertRaises(TimeoutError):
            finder.fetch(self.address + "/slow", 0.5)
        self.assertLess(time.monotonic() - t0, 1.5)

    def test_only_usual_pictures_are_opened(self) -> None:
        with self.assertRaises(OSError):
            finder.opened(encoded(picture(), "EPS"))
        with self.assertRaises(ValueError):
            finder.opened(encoded(Image.new("1", (10_000, 6_000)), "PNG"))


class AskTest(FinderTest):
    def test_a_stuck_question_is_asked_again(self) -> None:
        calls = []

        def model(*_args):
            calls.append(1)
            if len(calls) == 1:
                time.sleep(3)
            return {"n": len(calls)}

        self.put("_ask", model)
        t0 = time.monotonic()
        self.assertEqual(finder.ask("?"), {"n": 2})
        self.assertLess(time.monotonic() - t0, 2.5)

    def test_a_model_that_fails_is_followed_by_those_that_stand_in_for_it(self) -> None:
        asked = []

        def model(_question, _picture, _patience, model):
            asked.append(model)
            if model != "local/dmvm-nano":
                raise ConnectionError("down")
            return {"n": 1}

        self.put("_ask", model)
        self.assertEqual(finder.ask("?"), {"n": 1})
        self.assertEqual(asked, finder.model_choice.pool("eyes"))
        self.assertEqual(asked[1:], ["zai/glm-5.4", "anthropic/claude-opus-5-6", "local/dmvm-flash", "local/dmvm-nano"])

    def test_every_model_is_asked_in_a_way_it_accepts(self) -> None:
        """Claude Sonnet refuses to be told not to think, and thinks for longer than there is when nobody tells it to answer at once."""
        asked = []

        def opened(request, timeout):
            asked.append(json.loads(request.data))
            return io.BytesIO(b'{"choices": [{"message": {"content": "{\\"best\\": [1]}"}}]}')

        self.enterContext(mock.patch.object(finder.urllib.request, "urlopen", opened))
        for model in ("anthropic/claude-sonnet-5-6", "gpt-6-luna"):
            self.assertEqual(finder._ask("Which?", b"jpeg", 4, model), {"best": [1]})
        thinks, quick = asked
        self.assertEqual([(body["reasoning_effort"], "temperature" in body, "at once" in body["messages"][0]["content"][-1]["text"]) for body in asked], [("minimal", False, True), ("none", True, False)])
        self.assertEqual([part["type"] for part in thinks["messages"][0]["content"]], ["image_url", "text"])

    def test_no_answer_is_an_error_in_time(self) -> None:
        self.put("_ask", mock.Mock(side_effect=ConnectionError("down")))
        with self.assertRaises(ConnectionError):
            finder.ask("?")
        self.put("_ask", lambda *_: time.sleep(2))
        t0 = time.monotonic()
        with self.assertRaises(TimeoutError):
            finder.ask("?", patience=0.3)
        self.assertLess(time.monotonic() - t0, 1)


class SolidTest(FinderTest):
    def setUp(self) -> None:
        super().setUp()
        self.put("candidates", mock.Mock(return_value=[MODEL]))
        self.small = self.put("small", mock.Mock(return_value=picture()))
        self.make = self.put("make", mock.Mock(return_value=b"glb"))
        self.studio = self.put("studio", mock.Mock(lock=threading.Lock()))
        self.studio.run.return_value = {"low": False, "roams": 1.0, "pose": {}}
        self.studio.shot.return_value = encoded(picture(), "PNG")
        self.put("turned", mock.Mock(return_value=b"turned"))
        self.seen = {"is": "spotted cat", "finished": True, "likeness": 4, "front": 1}
        self.same = True
        self.asked = self.put("ask", mock.Mock(side_effect=self.model))

    def model(self, question: str, _picture=None, *_more, **_kw):
        if "Numbered pictures" in question:
            return {"best": [1]}
        if "One 3D model" in question:
            return self.seen
        if "b_can_be_a" in question:
            return {"b_can_be_a": self.same}
        return {"names": []}

    def test_the_model_says_what_it_sees_before_it_hears_a_name(self) -> None:
        self.assertEqual(finder.solid("Cheetah", "치타")["of"], "치타")
        look = next(c.args[0] for c in self.asked.call_args_list if "One 3D model" in c.args[0])
        self.assertNotIn("cheetah", look.lower())
        self.assertNotIn("치타", look)

    def test_a_model_recognised_by_its_very_name_is_shown(self) -> None:
        self.seen["is"], self.same = "Eiffel Tower", False
        self.assertIsNotNone(finder.solid("Eiffel tower", "에펠탑"))

    def test_another_thing_of_that_name_is_not_shown(self) -> None:
        self.seen["is"], self.same = "naval destroyer", False
        self.assertIsNone(finder.solid("Sejong the Great", "세종대왕"))
        self.assertEqual(list(finder.MATERIALS.iterdir()), [])

    def test_two_things_with_one_english_name_have_answers_of_their_own(self) -> None:
        self.assertEqual(finder.solid("Crane", "기중기")["of"], "기중기")
        self.same = False
        self.assertIsNone(finder.solid("Crane", "두루미"))

    def test_nothing_unchecked_is_shown_and_no_failure_is_remembered(self) -> None:
        self.asked.side_effect = ConnectionError("the model is down")
        self.assertIsNone(finder.solid("Cheetah", "치타"))
        self.assertEqual(list(finder.MATERIALS.iterdir()), [])
        self.asked.side_effect = self.model
        self.small.return_value = None  # the network is down
        self.assertIsNone(finder.solid("Cheetah", "치타"))
        self.small.return_value = picture()
        self.assertIsNotNone(finder.solid("Cheetah", "치타"))

    def test_there_is_none_is_remembered_for_a_day(self) -> None:
        self.same = False
        self.assertIsNone(finder.solid("Cheetah", "치타"))
        n = self.asked.call_count
        self.assertIsNone(finder.solid("Cheetah", "치타"))
        self.assertEqual(self.asked.call_count, n)
        os.utime(finder.known("Cheetah", "치타"), (0, 0))
        self.same = True
        self.assertIsNotNone(finder.solid("Cheetah", "치타"))

    def test_the_same_question_at_once_is_searched_once(self) -> None:
        found = []
        askers = [threading.Thread(target=lambda: found.append(finder.solid("Cheetah", "치타"))) for _ in range(8)]
        for t in askers:
            t.start()
        for t in askers:
            t.join()
        self.assertEqual(len({f["key"] for f in found}), 1)
        self.assertEqual(self.make.call_count, 1)


class StudioTest(FinderTest):
    def setUp(self) -> None:
        super().setUp()
        patch = mock.patch("os.killpg")
        self.killed = patch.start()
        self.addCleanup(patch.stop)

    def test_a_dead_browser_leaves_nothing_behind_and_is_replaced(self) -> None:
        studio = finder.Studio()
        homes = []

        def _open() -> None:
            studio.home = finder.tempfile.mkdtemp(prefix="velody-studio-")
            homes.append(Path(studio.home))
            studio.browser, studio.link = mock.Mock(poll=mock.Mock(return_value=None), pid=1), mock.Mock()

        with mock.patch.object(studio, "_open", _open):
            studio.open()
            first = studio.browser
            studio.link.recv.side_effect = EOFError
            with self.assertRaises(EOFError):
                studio.run("1")
            first.wait.assert_called()
            self.assertFalse(homes[0].exists())
            studio.open()
            self.assertIsNot(studio.browser, first)
            studio.close()
            self.assertFalse(homes[1].exists())

    def test_a_browser_that_does_not_come_up_is_not_kept(self) -> None:
        studio = finder.Studio()
        gone = mock.Mock(poll=mock.Mock(return_value=None), pid=1)

        def _open() -> None:
            studio.browser, studio.home = gone, "/nonexistent"
            raise TimeoutError("studio")

        with mock.patch.object(studio, "_open", _open), self.assertRaises(TimeoutError):
            studio.open()
        self.killed.assert_called_once()
        self.assertIsNone(studio.browser)


class PhotoTest(FinderTest):
    def setUp(self) -> None:
        super().setUp()
        self.shots = {f"https://photos.example/{i}.jpg": picture(i) for i in range(4)}
        for source in ("pokemon", "lead", "illustrations"):
            self.put(source, mock.Mock(return_value=[]))
        self.put("web", mock.Mock(return_value=[{"url": u, "thumb": u, "title": "치타", "source": "photos.example"} for u in self.shots]))
        self.put("fetch", lambda url, *_: encoded(self.shots[url]))
        self.answers = {"Wanted": {"best": [1, 2, 3, 4]}, "watermark over": {"marked": []}}
        self.asked = self.put("ask", mock.Mock(side_effect=lambda q, *_: next(a for k, a in self.answers.items() if k in q)))
        patch = mock.patch.object(finder.painter, "cut", side_effect=lambda photo, patience: f"cut-real-{photo.split('.')[0]}.webp")
        self.cut = patch.start()
        self.addCleanup(patch.stop)

    def test_pictures_come_without_their_background_unless_it_belongs_to_them(self) -> None:
        self.answers["Wanted"] = {"best": [1, 2], "whole": [2]}
        free, whole = (p["key"] for p in finder.photos("Cheetah", "치타"))
        self.assertRegex(free, r"^cut-real-\w+\.webp$")
        self.assertRegex(whole, r"^\w+\.jpg$")

    def test_a_page_title_with_a_percent_sign_loses_no_photo(self) -> None:
        """1.2.0: "100% ..." was read as a format of the question to the model, and all photos of that thing were lost."""
        self.put("web", mock.Mock(return_value=[{"url": u, "thumb": u, "title": "치타 100% 순종 %d %s", "source": "photos.example"} for u in self.shots]))
        self.assertEqual(len(finder.photos("Cheetah", "치타")), 3)
        self.assertIn("치타 100% 순종 %d %s", self.asked.call_args_list[0].args[0])

    def test_only_what_is_shown_is_cut(self) -> None:
        self.answers["watermark over"] = {"marked": [1]}
        self.assertEqual(len(finder.photos("Cheetah", "치타", 2)), 2)
        self.assertEqual(self.cut.call_count, 2)

    def test_no_photo_is_lost_for_its_background(self) -> None:
        """Nobody has said which of them belong to their surroundings, or there is no time left to cut them out."""
        self.answers["Wanted"] = {"best": [1, 2, 3], "whole": 2}
        self.assertEqual(len(finder.photos("Cheetah", "치타")), 3)
        self.cut.reset_mock()
        self.put("FREED_BY", 0.0)
        self.assertTrue(all(p["key"].endswith(".jpg") for p in finder.photos("Cheetah", "치타")))
        self.cut.assert_not_called()

    def test_every_picture_shown_once(self) -> None:
        self.shots["https://photos.example/1.jpg"] = self.shots["https://photos.example/0.jpg"].resize((900, 700))
        framed = Image.new("RGB", (800, 700), "white")
        framed.paste(self.shots["https://photos.example/0.jpg"], (80, 110))
        self.shots["https://photos.example/2.jpg"] = framed
        self.assertEqual(len(finder.photos("Cheetah", "치타")), 2)

    def test_pictures_with_somebodys_mark_are_left_out(self) -> None:
        self.answers["watermark over"] = {"marked": [1, 3]}
        self.assertEqual(len(finder.photos("Cheetah", "치타")), 2)

    def test_encyclopedia_pictures_survive_when_nobody_can_look_for_marks(self) -> None:
        url = "https://photos.example/0.jpg"
        self.put("lead", mock.Mock(return_value=[{"url": url, "thumb": url, "title": "치타", "source": "Wikipedia"}]))
        self.answers["watermark over"] = {}
        self.assertEqual([p["source"] for p in finder.photos("Cheetah", "치타")], ["Wikipedia"])

    def test_what_nobody_looked_at_is_not_shown(self) -> None:
        good = dict(self.answers)
        for question in good:
            for answer in ({}, {"best": None, "marked": None}):
                with self.subTest(question, answer=answer):
                    self.answers = {**good, question: answer}
                    self.assertEqual(finder.photos("Cheetah", "치타"), [])
        self.asked.side_effect = TimeoutError
        self.assertEqual(finder.photos("Cheetah", "치타"), [])

    def test_a_file_still_being_written_is_not_handed_out(self) -> None:
        photo = {"url": "https://photos.example/0.jpg"}
        key = finder.hashlib.sha1(photo["url"].encode()).hexdigest()[:12]
        (finder.MATERIALS / f"{key}.part").write_bytes(b"half")
        self.assertEqual(finder.keep_photo(photo), key + ".jpg")

    def test_a_picture_that_breaks_off_is_not_kept(self) -> None:
        self.put("fetch", lambda *_: encoded(picture())[:4000])
        self.assertIsNone(finder.keep_photo({"url": "https://photos.example/0.jpg"}))


class MemeTest(FinderTest):
    """Memes are searched for on the web; only entries that speak of the name and arrive are kept."""

    def setUp(self) -> None:
        super().setUp()
        self.page = ""
        self.urls: list[str] = []
        self.put("fetch", self.fetch)

    def fetch(self, url: str, *_args) -> bytes:
        self.urls.append(url)
        return self.page.encode()

    @staticmethod
    def entry(url: str, title: str, page: str = "https://example.com/p", thumb: str = "") -> str:
        m = {"murl": url, "t": title, "purl": page, "turl": thumb or url}
        return f'<a class="iusc" href="#" m="{html.escape(json.dumps(m))}"></a>'

    def asked(self, url: str) -> dict:
        return urllib.parse.parse_qs(urllib.parse.urlsplit(url).query)

    def test_query_formation(self) -> None:
        for args, kwargs, expected in (
            (("강동원", "Kang Dong-won"), {}, "강동원 짤"),
            (("", "Kang Dong-won"), {}, "Kang Dong-won meme"),
            (("강동원", "Kang Dong-won"), {"query": "강동원 표정"}, "강동원 표정"),
        ):
            with self.subTest(args=args, kwargs=kwargs):
                self.urls.clear()
                self.assertEqual(finder.memes(*args, **kwargs), [])
                self.assertEqual(len(self.urls), 1)
                self.assertTrue(self.urls[0].startswith("https://www.bing.com/images/async?"))
                asked = self.asked(self.urls[0])
                self.assertEqual(asked["q"], [expected])
                self.assertEqual(asked["first"], ["0"])
                self.assertEqual(asked["count"], ["35"])

    def test_filtering_parsing_and_shape(self) -> None:
        good = self.entry("https://photos.example/a.jpg", "강동원 짤 모음", "https://www.photos.example/a")
        duplicate = self.entry("https://photos.example/a.jpg", "강동원 again", "https://example.com/dup")
        stock_page = self.entry("https://photos.example/b.jpg", "강동원 짤", "https://www.shutterstock.com/b")
        stock_image = self.entry("https://www.alamy.com/c.jpg", "강동원 짤", "https://example.com/c")
        unrelated = self.entry("https://photos.example/d.jpg", "다른 사람", "https://example.com/d")
        titled = self.entry("https://photos.example/e.jpg", "배우 강동원", "https://example.com/e")
        in_url = self.entry("https://photos.example/강동원.jpg", "meme", "https://example.com/f")
        self.page = "".join(("<html>", stock_page, stock_image, unrelated, good, duplicate, titled, in_url, "</html>"))
        keep = self.put("keep_photo", mock.Mock(side_effect=lambda p: "k-" + p["url"].rsplit("/", 1)[-1].split(".")[0]))
        out = finder.memes("강동원", "Kang Dong-won", 2, query="강동원 짤")
        self.assertEqual([o["key"] for o in out], ["k-a", "k-e"])
        self.assertEqual([o["of"] for o in out], ["강동원", "강동원"])
        self.assertEqual([o["source"] for o in out], ["photos.example", "example.com"])
        self.assertEqual([o["kind"] for o in out], ["meme", "meme"])
        self.assertEqual(keep.call_count, 3)

    def test_english_name_and_alike_title(self) -> None:
        self.page = "".join((
            self.entry("https://photos.example/1.jpg", "another actor", "https://example.com/1"),
            self.entry("https://photos.example/2.jpg", "KangDongWon reaction", "https://example.com/2"),
        ))
        keep = self.put("keep_photo", mock.Mock(return_value="k-2"))
        out = finder.memes("", "Kang Dong-won", 2)
        self.assertEqual(out, [{"key": "k-2", "of": "Kang Dong-won", "source": "example.com", "kind": "meme"}])
        self.assertEqual(keep.call_count, 1)

    def test_custom_query_still_requires_the_name(self) -> None:
        self.page = "".join((
            self.entry("https://photos.example/1.jpg", "표정 짤", "https://example.com/1"),
            self.entry("https://photos.example/2.jpg", "강동원 표정", "https://example.com/2"),
        ))
        self.put("keep_photo", mock.Mock(side_effect=lambda p: p["url"].rsplit("/", 1)[-1]))
        out = finder.memes("강동원", "", 2, query="표정")
        self.assertEqual([o["key"] for o in out], ["2.jpg"])

    def test_failed_downloads_are_skipped(self) -> None:
        self.page = "".join(self.entry(f"https://photos.example/{i}.jpg", f"강동원 {i}", f"https://example.com/{i}") for i in range(1, 4))

        def keep(photo: dict) -> str | None:
            if photo["url"].endswith("1.jpg"):
                raise OSError("down")
            if photo["url"].endswith("2.jpg"):
                return None
            return "k-3"

        self.put("keep_photo", mock.Mock(side_effect=keep))
        self.assertEqual([o["key"] for o in finder.memes("강동원", "")], ["k-3"])

    def test_broken_entry_keeps_the_good_ones(self) -> None:
        broken = '<a class="iusc" href="#" m="{broken"></a>'
        missing = '<a class="iusc" href="#" m="' + html.escape(json.dumps({"t": "강동원"})) + '"></a>'
        good = self.entry("https://photos.example/1.jpg", "강동원", "https://example.com/1")
        self.page = broken + missing + good
        self.put("keep_photo", mock.Mock(return_value="k-1"))
        self.assertEqual([o["key"] for o in finder.memes("강동원", "")], ["k-1"])

    def test_failures_are_empty(self) -> None:
        self.put("fetch", mock.Mock(side_effect=OSError("down")))
        self.assertEqual(finder.memes("강동원", "Kang Dong-won"), [])
        self.put("fetch", self.fetch)
        self.page = "nothing useful here"
        self.assertEqual(finder.memes("강동원", ""), [])
        self.page = '<a class="iusc" href="#" m="{broken"></a>'
        self.assertEqual(finder.memes("강동원", ""), [])
        self.assertEqual(finder.memes(), [])


class WebTest(FinderTest):
    """Pictures of the web: Naver's search is asked first, because Bing answers this machine with pictures of something else for Korean names (measured 2026-12-25)."""

    def setUp(self) -> None:
        super().setUp()
        self.urls: list[str] = []
        self.naver_knows = True
        self.put("fetch", self.fetch)

    def fetch(self, url: str, *_args) -> bytes:
        self.urls.append(url)
        if "search.naver.com" in url:
            entry = {"type": "image", "originalUrl": "https://photos.example/n.jpg", "thumb332": "https://photos.example/n-t.jpg", "title": "<b>치타</b> 달리는 모습", "source": "웹", "link": "https://www.photos.example/p"}
            return b"<html>" + (json.dumps(entry).encode() if self.naver_knows else b"") + b"</html>"
        m = {"murl": "https://photos.example/b.jpg", "t": "치타 사진", "purl": "https://example.com/b", "turl": "https://photos.example/b-t.jpg"}
        return f'<a class="iusc" href="#" m="{html.escape(json.dumps(m))}"></a>'.encode()

    def test_a_korean_name_is_looked_for_at_naver_and_at_bing_only_when_naver_knows_none(self) -> None:
        self.assertEqual([p["url"] for p in finder.web("치타")], ["https://photos.example/n.jpg"])
        self.assertEqual(len(self.urls), 1, "Bing was asked although Naver knew the pictures")
        self.naver_knows = False
        self.assertEqual([p["url"] for p in finder.web("치타")], ["https://photos.example/b.jpg"])


if __name__ == "__main__":
    unittest.main()
