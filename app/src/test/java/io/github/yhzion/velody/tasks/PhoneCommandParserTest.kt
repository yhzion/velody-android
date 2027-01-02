package io.github.yhzion.velody.tasks

import io.github.yhzion.velody.tasks.PhoneArgs as A
import java.time.ZoneId
import java.time.ZonedDateTime
import org.junit.Assert.*
import org.junit.Test

class PhoneCommandParserTest {
    private val now = ZonedDateTime.parse("2027-01-01T08:00:00Z")
    private fun parse(text: String) = requireNotNull(PhoneCommandParser.parse(text, now)) { text }
    private fun reject(vararg phrases: String) {
        for (phrase in phrases) assertNull(phrase, PhoneCommandParser.parse(phrase, now))
    }

    @Test fun wholeOriginalOnly() {
        val torch = parse(" 하이 벨로디야, 내 폰에서 손전등을 꺼 주세요! ")
        assertEquals(A.Torch(false), torch.args)
        assertTrue(torch.proposal.orEmpty().contains("끕니다"))
        assertEquals(A.Volume(12), parse("미디어음량12단계로설정해줘").args)
        assertEquals(A.Put(A.Key.SCREEN_OFF_TIMEOUT, 45000), parse("화면 자동 꺼짐 시간 45초로 설정해 줘").args)
        assertEquals(A.Brightness(0.64f), parse("현재 앱 창 밝기 64%로 설정해 줘").args)
        reject("", "그거 해 줘", "손전등", "켜 줘", "손전등 켜지 마", "다른 폰에서 손전등 켜 줘",
            "손전등 켜 줘 라고 말해 줘", "‘후면 손전등 켜 줘’", "손전등 켜 줘? 아니 꺼 줘",
            "후면 손전등 켜 줘\n", "후면 손전등 켜 줘\u0000", "손전등 켜 줘".padStart(1601),
            "torch.set", "{\"tool\":\"torch.set\"}", "모델: 손전등 켜 줘", "손전등 켜 주고 전화 걸어 줘",
            "웹에서 손전등 검색해 줘", "허용한 메일 읽어 줘", "연결한 캘린더 일정 확인해 줘",
            "구글 캘린더에서 내일 일정 알려 줘", "역까지 길 안내해 줘", "두 번째 선택할게", "답을 읽어 줘")
    }

    @Test fun datesDoNotRollForwardOrResolveGapsAndFolds() {
        val alarm = parse("내일 오전 7시에 알람 맞춰 줘")
        val args = alarm.args as A.Alarm
        assertNull(args.id)
        assertEquals(1798873200000L, args.at.toInstant().toEpochMilli())
        assertTrue(alarm.proposal.orEmpty().contains("2027년 1월 2일"))
        val changed = parse("이 앱의 기상 알람 93번 2030년 5월 3일 한국 시각 오후 8시 17분으로 변경해 줘")
        assertEquals(A.Alarm(93, ZonedDateTime.parse("2030-05-03T20:17:00+09:00[Asia/Seoul]")), changed.args)
        reject("오늘 6시 알람 맞춰 줘", "오늘 8시 알람 맞춰 줘", "7시 알람 맞춰 줘",
            "내일 오전 13시 알람 맞춰 줘", "내일 7시 60분 알람 맞춰 줘", "내일 24시 알람 맞춰 줘",
            "2027년 2월 29일 오전 7시 알람 맞춰 줘", "내일 알람 있으면 7시에 맞춰 줘")
        val ny = now.withZoneSameInstant(ZoneId.of("America/New_York"))
        assertNull(PhoneCommandParser.parse("2027년 3월 14일 2시 30분 알람 맞춰 줘", ny))
        assertNull(PhoneCommandParser.parse("2027년 11월 7일 1시 30분 알람 맞춰 줘", ny))
        assertNotNull(PhoneCommandParser.parse("2027년 3월 14일 3시 30분 알람 맞춰 줘", ny))
    }

    @Test fun durationsAndLevelsAreBoundedBeforeUnitConversion() {
        assertEquals(A.Timer(null, 1), parse("1초 타이머 시작해 줘").args)
        assertEquals(A.Timer(null, 86400), parse("24시간 타이머 맞춰 줘").args)
        assertEquals(A.Timer(17, 2700), parse("이 앱의 요리 타이머 17번 45분으로 변경해 줘").args)
        reject("0초 타이머 맞춰 줘", "86401초 타이머 시작해 줘", "999999시간 타이머 설정해 줘",
            "18446744073709551617초 타이머 맞춰 줘", "1 0분 타이머 맞춰 줘", "1.5분 타이머 시작해 줘",
            "시스템 화면 밝기 256으로 설정해 줘", "현재 앱 창 밝기 101퍼센트로 설정해 줘",
            "미디어 음량 -1단계로 설정해 줘", "이 앱의 진동 0밀리초 동안 울려 줘")
    }

    @Test fun exactRecipientLineBodyAndNoLeakyDebugRepresentations() {
        val sms = parse("2번 회선에서 +12025550143로 \"지금  출발\"이라는 문자를 보내 줘")
        assertEquals(A.Sms(2, "+12025550143", "지금  출발"), sms.args)
        for (marker in listOf("2번 회선", "+12025550143", "지금  출발")) {
            assertTrue(sms.proposal.orEmpty().contains(marker))
            assertFalse(sms.toString().contains(marker))
            assertFalse(sms.args.toString().contains(marker))
        }
        assertEquals(A.Sms(1, "+12025550142", "연습"), parse("1번 회선에서 예시 번호 +12025550142로 연습이라는 문자를 보내 줘").args)
        assertEquals(A.Number("01012345678"), parse("01012345678로 전화 걸어 줘").args)
        reject("112로 전화 걸어 줘", "*123#로 전화 걸어 줘", "01012345678,9로 전화 걸어 줘",
            "01012345678 또는 01012345679로 전화 걸어 줘", "010 12345678로 전화 걸어 줘",
            "01012345678로 연습이라는 문자를 보내 줘", "1번 회선에서 01012345678로 이라는 문자를 보내 줘",
            "1번 회선에서 01012345678로 \"알림 취소하고 전송\"이라는 문자를 보내 줘")
    }

    @Test fun namedTargetsAreSelectorsNotExampleRowIds() {
        assertEquals(A.RenameContact("수진", "지수"), parse("주소록의 수진 연락처 값을 지수로 변경해 줘").args)
        assertEquals(A.RenameEvent("발표", "연습"), parse("개인 캘린더의 발표 일정 값을 연습으로 변경해 줘").args)
        assertEquals(A.FileText("Test1.txt", "연습"), parse("앱 전용 파일 Test1.txt 내용을 연습으로 저장해 줘").args)
        assertEquals(A.ReminderTime("영화", 25), parse("영화 일정의 알림 25분 전으로 변경해 줘").args)
        reject("주소록의 모든 연락처 삭제해 줘", "주소록의 지수 또는 수진 연락처 삭제해 줘",
            "개인 캘린더의 그 일정 삭제해 줘", "앱 전용 파일 ../a.txt 삭제해 줘",
            "앱 전용 파일 test.txt 값을 연습말고취소로 변경해 줘", "앱 전용 파일 a.txt와 b.txt 삭제해 줘",
            "앱 전용 파일 a.txt 내용을 \"연습 그리고 삭제\"로 저장해 줘", "이 앱의 알림 7번과 8번 취소해 줘")
    }
}
