"""Whoever asks for a thing in 3D gets the thing itself, whatever else is known of it."""
import asyncio
import unittest

from test_stage_walls import HELLO, SessionCase

import streams

SOLID = {"key": "3d-1.glb", "kind": "solid", "of": "뮤", "source": "Pokémon 3D API"}
PHOTO = {"key": "mew.jpg", "kind": "photo", "of": "뮤", "source": "위키미디어 공용"}
VIDEO = {"key": "yt-1", "kind": "video", "of": "뮤", "source": "YouTube"}
WEB = {"web": {"facts": [{"what": "키", "value": "0.4m"}]}}  # still at hand from the question before


class SolidScreenTest(SessionCase):
    def drawn(self, ask: str, data: dict, late: list[dict] | None = None) -> streams.Answer:
        async def day() -> streams.Answer:
            a = streams.Answer("q1", "fake/one", ask, data, HELLO)
            if late:
                async def come():
                    await a.told.wait()
                    a.see(late)
                a.coming = asyncio.create_task(come())
            await a.run()
            return a
        return asyncio.run(day())

    def test_it_is_the_great_picture_beside_facts_and_films(self) -> None:
        for ask in ("뮤를 3D로 만들어서 보여줘", "방금 말한 뮤를 3d 로 보여줘", "뮤 3D 모델 보여줘", "뮤를 입체적으로 보여줘"):
            with self.subTest(ask):
                a = self.drawn(ask, {**WEB, "materials": [VIDEO, PHOTO, SOLID]})
                self.assertIn(SOLID["key"], a.now.get("thing", ""))
                self.assertNotIn("main", a.now)

    def test_a_product_that_is_asked_for_in_3d_is_not_left_a_photo(self) -> None:
        a = self.drawn("뮤 인형을 3D로 보여줘", {**WEB, "goods": ["뮤"], "materials": [PHOTO, SOLID]})
        self.assertIn(SOLID["key"], a.now.get("thing", ""))

    def test_it_takes_its_place_when_it_comes_late(self) -> None:
        a = self.drawn("뮤를 3D로 보여줘", {**WEB, "pending": ["뮤 3D 모델"]}, late=[PHOTO, SOLID])
        self.assertIn(SOLID["key"], a.now.get("thing", ""))

    def test_other_questions_show_the_true_photo_of_what_the_web_tells_of_not_its_model(self) -> None:
        for ask in ("뮤 키가 얼마야?", "3D 프린터 가격 알려줘"):
            a = self.drawn(ask, {**WEB, "materials": [PHOTO, SOLID]})
            self.assertIn(PHOTO["key"], a.now["thing"], ask)
            self.assertNotIn(SOLID["key"], "".join(a.now.values()), ask)


if __name__ == "__main__":
    unittest.main()
