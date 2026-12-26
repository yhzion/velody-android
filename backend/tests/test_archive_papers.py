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

from test_stage_sandbox import HOME, StageTest, common, director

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


def served(url: str):
    connection = SimpleNamespace(remote_address=("127.0.0.1", 50000), respond=ServerProtocol().reject)
    return asyncio.run(director.process_request(connection, Request("/" + url, Headers({"Host": "127.0.0.1:8122"}))))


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

    def test_the_pages_of_a_pdf_are_pictures_the_server_gives_out(self) -> None:
        def pdftoppm(command, **_):
            for n in (1, 2):
                Path(f"{command[-1]}-{n:02}.jpg").write_bytes(b"jpg%d" % n)

        self.program.side_effect = pdftoppm
        got = paper.shown(document("조사.pdf", b"%PDF-1.4"))
        self.assertEqual([served(url).body for url in got["pages"]], [b"jpg1", b"jpg2"])
        self.assertFalse(got.get("more"))

    def test_a_page_of_html_is_given_out_shut_in_with_no_way_out(self) -> None:
        got = paper.shown(document("시안.html", "<script>document.title = 1</script>"))
        answer = served(got["html"])
        rules = answer.headers["Content-Security-Policy"]
        self.assertEqual(answer.status_code, 200)
        self.assertIn("sandbox allow-scripts", rules)
        self.assertIn("default-src 'none'", rules)
        self.assertNotIn("allow-same-origin", rules)
        self.assertIn("frame-src 'self'", served("index.html").headers["Content-Security-Policy"])

    def test_what_cannot_be_shown_is_said_and_a_link_is_not_followed(self) -> None:
        self.assertIn("note", paper.shown(document("모음.zip", b"PK")))
        self.assertIn("note", paper.shown(DOCS / "없는.md"))
        self.assertIn("note", paper.shown(document("깨진.docx", b"not a zip")))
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


if __name__ == "__main__":
    unittest.main()
