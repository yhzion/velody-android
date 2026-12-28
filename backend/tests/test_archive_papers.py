"""A document his agent has placed for him, opened from his archive on the screen."""

import asyncio
import json
import unittest
import zipfile
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

from websockets.datastructures import Headers
from websockets.http11 import Request
from websockets.server import ServerProtocol

from test_stage_sandbox import HOME, TOKEN, StageTest, common, director

import cards
import paper
from memory import Memory

DOCS = HOME / "Documents/벨로디"

WORD = """<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>
<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>안경 비교</w:t></w:r></w:p>
<w:p><w:r><w:t>두 제품을 </w:t></w:r><w:r><w:t>비교했다.</w:t></w:r></w:p>
<w:p><w:pPr><w:numPr/></w:pPr><w:r><w:t>가볍다</w:t></w:r></w:p>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>항목</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>G2</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
</w:body></w:document>"""

SHEET = {
    "xl/sharedStrings.xml": '<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><si><t>항목</t></si><si><t>값</t></si></sst>',
    "xl/worksheets/sheet1.xml": '<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>'
    '<row><c r="A1" t="s"><v>0</v></c><c r="C1" t="s"><v>1</v></c></row><row><c r="A2" t="inlineStr"><is><t>무게</t></is></c><c r="C2"><v>36</v></c></row></sheetData></worksheet>',
}


def document(name: str, content: str | bytes) -> Path:
    DOCS.mkdir(parents=True, exist_ok=True)
    path = DOCS / name
    path.write_bytes(content.encode() if isinstance(content, str) else content)
    return path


def packed(name: str, parts: dict[str, str]) -> Path:
    DOCS.mkdir(parents=True, exist_ok=True)
    path = DOCS / name
    with zipfile.ZipFile(path, "w") as out:
        for part, text in parts.items():
            out.writestr(part, text)
    return path


def served(url: str, owner=True, **headers):
    connection = SimpleNamespace(remote_address=("127.0.0.1", 50000), respond=ServerProtocol().reject)
    if owner:
        headers["Cookie"] = f"velody={TOKEN}"
    return asyncio.run(director.process_request(connection, Request("/" + url, Headers({"Host": "127.0.0.1:8122", **headers}))))


class ShownTest(StageTest):
    def test_markdown_and_tables_are_read_as_blocks(self) -> None:
        got = paper.shown(document("검토.md", "# 제목\n\n첫 줄과\n**둘째** 줄\n\n- 하나\n1. 둘\n\n| 이름 | 값 |\n|---|---|\n| 가 | 1 |\n"))
        self.assertEqual(got["blocks"], [{"h": "제목"}, {"p": "첫 줄과 둘째 줄"}, {"li": "하나"}, {"li": "둘"}, {"table": [["이름", "값"], ["가", "1"]]}])
        self.assertEqual(paper.shown(document("표.csv", "a,b\n1,\"x,y\"\n"))["blocks"], [{"table": [["a", "b"], ["1", "x,y"]]}])

    def test_a_word_paper_keeps_its_headings_lists_and_tables(self) -> None:
        got = paper.shown(packed("비교.docx", {"word/document.xml": WORD}))
        self.assertEqual(got["blocks"], [{"h": "안경 비교"}, {"p": "두 제품을 비교했다."}, {"li": "가볍다"}, {"table": [["항목", "G2"]]}])

    def test_a_workbook_is_shown_as_tables_with_its_cells_in_their_columns(self) -> None:
        got = paper.shown(packed("표.xlsx", SHEET))
        self.assertEqual(got["blocks"], [{"table": [["항목", "", "값"], ["무게", "", "36"]]}])
        both = paper.shown(packed("두표.xlsx", {**SHEET, "xl/worksheets/sheet2.xml": SHEET["xl/worksheets/sheet1.xml"]}))
        self.assertEqual([block["h"] for block in both["blocks"] if "h" in block], ["Sheet 1", "Sheet 2"])

    def test_a_presentation_is_shown_slide_by_slide(self) -> None:
        slide = '<p:sld xmlns:p="urn:p" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:p><a:r><a:t>계획</a:t></a:r></a:p></p:sld>'
        got = paper.shown(packed("발표.pptx", {"ppt/slides/slide1.xml": slide, "ppt/slides/slide2.xml": slide}))
        self.assertEqual(got["blocks"], [{"h": "Slide 1"}, {"p": "계획"}, {"h": "Slide 2"}, {"p": "계획"}])

    def test_the_pages_of_a_pdf_are_pictures_the_server_gives_out(self) -> None:
        def pdftoppm(command, **_):
            for n in (1, 2):
                Path(f"{command[-1]}-{n:02}.jpg").write_bytes(b"jpg%d" % n)

        self.program.side_effect = pdftoppm
        got = paper.shown(document("조사.pdf", b"%PDF-1.4"))
        self.assertEqual([served(url).body for url in got["pages"]], [b"jpg1", b"jpg2"])
        self.assertEqual(served(got["pages"][0], False).status_code, 403)
        self.assertFalse(got.get("more"))

    def test_a_page_of_html_is_given_out_shut_in_with_no_way_out(self) -> None:
        got = paper.shown(document("시안.html", "<script>document.title = 1</script>"))
        answer = served(got["html"])
        rules = answer.headers["Content-Security-Policy"]
        self.assertEqual(answer.status_code, 200)
        self.assertIn("sandbox;", rules)
        self.assertIn("default-src 'none'", rules)
        self.assertNotIn("allow-scripts", rules)
        self.assertNotIn("allow-same-origin", rules)
        self.assertEqual(answer.headers["Cache-Control"], "no-store")
        self.assertIn("frame-src 'self'", served("index.html").headers["Content-Security-Policy"])

    def test_old_previews_expire_without_removing_the_original(self):
        original = document("과거.html", "<p>과거</p>")
        url = paper.shown(original)["html"]
        with mock.patch.object(paper.time, "time", return_value=paper.time.time() + 90000):
            paper.prune()
        self.assertEqual(served(url).status_code, 404)
        self.assertEqual(original.read_text(), "<p>과거</p>")

    def test_only_a_current_playback_link_serves_the_episode_and_its_ranges(self):
        media = director.podcast_media
        episode = "velody-pod-" + "ae" * 16
        with mock.patch.object(media, "TOKEN_FILE", common.TOKEN_FILE), mock.patch.object(media, "FOLDER", HOME):
            media.episode_file(episode).write_bytes(b"episode")
            url = media.playback_url("", episode, media.signing_key())[1:]
            self.assertEqual(served(url, False).body, b"episode")
            for span, expected in [("bytes=0-2", b"epi"), ("bytes=3-", b"sode")]:
                response = served(url, False, Range=span)
                self.assertEqual((response.status_code, response.body, response.headers["Cache-Control"]), (206, expected, "no-store"))
            for wrong in (url.split("?")[0], url.replace(episode, "velody-pod-" + "bc" * 16), url[:-1] + ("0" if url[-1] != "0" else "1")):
                self.assertEqual(served(wrong, False).status_code, 403)
            with mock.patch.object(media.time, "time", return_value=media.time.time() + media.LIFETIME_S + 1):
                self.assertEqual(served(url, False).status_code, 403)

    def test_what_cannot_be_shown_is_said_and_a_link_is_not_followed(self) -> None:
        self.assertEqual(paper.shown(document("모음.zip", b"PK"))["note"], "This file can't be opened here. It is still on your computer.")
        self.assertEqual(paper.shown(DOCS / "없는.md")["note"], "This file is no longer there. It may have been moved or deleted.")
        self.assertIn("note", paper.shown(document("깨진.docx", b"not a zip")))
        self.assertIn("note", paper.shown(packed("본문없음.docx", {"word/document.xml": "<document/>"})))
        (HOME / "secret.txt").write_text("secret")
        link = DOCS / "link.txt"
        link.symlink_to(HOME / "secret.txt")
        self.assertIn("note", paper.shown(link))


class Page:
    def __init__(self):
        self.got: list[dict] = []

    async def send(self, raw: str) -> None:
        self.got.append(json.loads(raw))


class OpenTest(StageTest):
    def setUp(self) -> None:
        super().setUp()
        self.memory = Memory(HOME / "memory.db")
        patch = mock.patch.object(cards, "his_archive", lambda: self.memory)
        patch.start()
        self.addCleanup(patch.stop)
        self.memory.keep_task("a", "안경 비교해 줘", "done", 1.0, 2.0, "", [str(document("비교.md", "# 안경"))])

    def ask(self, **msg) -> dict:
        page, session = Page(), director.Session("fold")
        asyncio.run(session.table.touched(page, {"type": "archive", **msg}))
        return page.got[-1]

    def test_a_document_of_a_task_is_opened_by_its_number_and_never_by_a_path(self) -> None:
        listed = self.ask(do="list", value="비교.md")["tasks"]
        self.assertEqual([(task["id"], task["files"]) for task in listed], [("a", ["비교.md"])])
        opened = self.ask(do="open", value="a", n=0)
        self.assertEqual((opened["value"], opened["n"], opened["name"], opened["blocks"]), ("a", 0, "비교.md", [{"h": "안경"}]))
        for wrong in ({"value": "a", "n": 1}, {"value": "a", "n": -1}, {"value": str(DOCS / "비교.md"), "n": 0}, {"value": "a"}):
            with self.subTest(wrong):
                self.assertIn("note", self.ask(do="open", **wrong))

    def test_a_removed_or_replaced_reference_is_not_opened(self) -> None:
        self.memory.keep_task("a", "안경 비교해 줘", "done", 1.0, 2.0)
        self.assertIn("note", self.ask(do="open", value="a", n=0))
        self.memory.keep_task("a", "안경 비교해 줘", "replaced", 1.0, 2.0, "", [str(DOCS / "비교.md")])
        self.assertIn("note", self.ask(do="open", value="a", n=0))


if __name__ == "__main__":
    unittest.main()
