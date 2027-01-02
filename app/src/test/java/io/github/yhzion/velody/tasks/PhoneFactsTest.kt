package io.github.yhzion.velody.tasks

import android.app.AlarmManager
import android.app.PendingIntent
import android.content.ContextWrapper
import android.content.Intent
import android.os.BatteryManager
import io.github.yhzion.velody.tasks.PhoneQuery.*
import java.time.Instant
import java.time.ZoneId
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowStatFs

class PhoneFactsTest {
    private fun expect(query: PhoneQuery?, vararg questions: String) {
        for (question in questions) assertEquals(question, query, phoneQuery(question))
    }

    @Test fun alarmTimeAndDaySurviveSpeechSpacingAndParticles() {
        expect(NEXT_ALARM,
            "벨로디야, 다음 알람 언제야?", "시계의 첫 번째 알람 시각", "내 폰에서 첫 번째 알람이 몇 시인지 알려 줘",
            "첫 알람을 확인해 줘", "다음 알람은 언제죠?", "알람 몇 시야", "알람이 언제 울려요?",
            "제일 먼저 울리는 알람은 몇 시인가요?", "알람 몇 시에 맞춰 놨어?", "몇 시에 알람이 울려?",
            "알람 몇 시로 해 뒀더라?", "다음 알람 몇 시지?", "알람 몇 시에 맞춰져 있어?", "알람 몇 시로 설정돼 있나요?",
            "다음으로 울리는 알람이 언제인지 확인해 주세요", "벨로디야, 혹시 지금 내 폰에 다음 알람이 몇 시예요?",
            "하이 벨로디! 제 휴대폰의 시계 앱에서 다음 알람 시간을 좀 알려 주세요.")
        expect(TODAY_ALARM, "벨로디야, 오늘 첫 알람 몇 시야?", "오늘알람있나요", "이 폰에 오늘 설정된 첫 알람은 언제예요?")
        expect(TOMORROW_ALARM, "내일 첫 알람이 몇 시인지 알려 줘", "내일 알람 있어?", "내일은 제 폰에서 첫번째 알람이 언제 울리나요?")
    }

    @Test fun colloquialTimeQuestionsDoNotAuthorizeRecommendationsOrNamedDevices() {
        expect(TOMORROW_ALARM, "나 내일 알람 몇 시로 맞췄지?")
        expect(NEXT_ALARM, "시계 앱에서는 제가 설정한 첫 알람이 몇 시인지 알려 주실 수 있을까요?")
        expect(NEXT_ALARM, "제 휴대폰에서는 다음 알람이 몇 시에 울려요?", "알람이 몇 시에 울릴 거야?")
        expect(NEXT_ALARM, "나 알람 몇 시에 맞춰 놨지?", "다음 알람이 언제 울리는 거야?", "첫 알람 시각을 알 수 있을까요?")
        expect(null, "알람 몇 시로 맞출까?", "내일 첫 알람은 몇 시가 좋을까?", "추천 알람 앱 있어?")
        expect(UNSUPPORTED, "지수 폰 알람 몇 시에 맞춰 놨지?", "침실 스피커에서 다음 알람이 언제 울리는 거야?",
            "꺼 둔 첫 알람 시각", "시계 앱에 맞춰 놓은 알람 중 위에서 첫 번째 알람 시각")
    }

    @Test fun batteryChargeAndFreeSpaceAreDifferentQuestions() {
        expect(BATTERY, "밧데리 몇 프로야?")
        expect(CHARGING, "완충됐어?", "충전 상태가 어떻게 돼?")
        expect(STORAGE, "스토리지 얼마나 남았어?")
        expect(BATTERY, "이 폰에 남은 배터리를 알려 줘")
        expect(BATTERY, "배터리 몇 퍼센트야?", "이 폰 배터리가 지금 몇 프로예요?", "벨로디야 배터리 얼마 남았니?",
            "내 배터리 잔량을 확인해 줄래?", "현재배터리몇%야", "배터리 알려 줘")
        expect(CHARGING, "충전 중이야?", "지금 충전되고 있나요?", "배터리가 충전 중인지 알려 줘", "내 휴대폰이 충전 중이에요?",
            "충전 중 맞아?", "지금 충전이 되는 중이니?", "충전하고 있는지 확인해 주세요")
        expect(STORAGE, "내부 저장 공간 얼마나 남았어?", "내장 저장 공간 얼마나 남았어?", "저장공간이 몇 기가 남았나요?",
            "내 폰에서 남은 저장 공간을 알려 주세요", "벨로디야, 저장 공간은 얼마나 남아 있는지 확인해 줘")
    }

    @Test fun anotherDeviceAppOrRowNeverSelectsTheLocalSource() {
        expect(UNSUPPORTED,
            "다른 폰 배터리 알려 줘", "배터리 알려 줘, 다른 폰 거", "배터리 몇 퍼센트야? 말고 다른 폰에서",
            "벨벳에서 첫 알람 몇 시야?", "폴드8 다음 알람 언제야?", "내 갤럭시 워치 충전 중이야?", "아이폰 알람 언제 울려?",
            "삼성 시계의 첫 번째 알람 시각", "구글 시계 앱의 다음 알람 언제야?", "꺼진 첫 알람은 몇 시야?",
            "비활성화된 알람이 몇 시인지 알려 줘", "시계 앱 알람 목록 보여 줘", "시계의 첫 번째 알람 행 시각",
            "시계 앱에서 맨 위 알람 몇 시야?", "시계 알람 목록에서 첫 번째 알람이 몇 시야?", "두 번째 알람 알려 줘",
            "시계에 표시된 순서대로 첫 알람 시각", "시계의 첫 번째 알람 목록 행", "꺼져 있는 알람 시각", "내 시계의 첫 번째 알람 시각",
            "알람이 몇 개 있어?", "배터리 수명 얼마나 남았어?", "SD 카드 저장 공간 얼마나 남았어?", "충전기 연결됐어?")
    }

    @Test fun noPartialReadingOrHandoffForAppDataAndCombinedRequests() {
        expect(UNSUPPORTED,
            "배송 조회", "내 폰에서 배송 조회해 줘", "카톡에 안 읽은 메시지가 몇 개야?", "은행 앱에서 잔액 확인해 줘",
            "내 폰으로 오늘 온 메일 읽어 줄래?", "휴대폰 앱에서 내일 일정 확인해 줘", "메일 앱에서 안 읽은 메일 몇 개야?",
            "거래 내역 조회해 줘", "남은 용량 알려 줘", "다른 기기에서 스토리지 얼마나 남았어?",
            "벨로디야, 다른 휴대전화인 별빛에서 내일 회의 메일 찾아 줘.",
            "내 폰에서 최근 통화 내역 알려 줘", "시계 앱에서 타이머 확인해 줘", "내 폰에 있는 사진 몇 장이야?",
            "배터리 몇 퍼센트야? 그리고 알람 맞춰 줘", "알람 확인하고 지워 줘", "충전 중이야? 배터리는 몇 프로야?",
            "시계 앱을 열고 첫 알람 알려 줘", "내일 알람 있어? 없으면 7시에 맞춰 줘", "배터리 알려 주지 마",
            "내 폰의 최근 주문 내역", "충전 중인지 보고 알람 맞춰 줘", "배터리 알려 주고 웹 검색해 줘", "내일 알람 있으면 지워 줘")
    }

    @Test fun correctionsAndSecondClausesNeverSelectAField() {
        expect(UNSUPPORTED, "충전 중이야? 아니, 됐어", "첫 알람 확인 말고 배터리 알려 줘", "배터리 잔량 확인하고 절약 모드 켜 줘",
            "배터리 잔량 확인 후 메일 보내 줘", "다음 알람이 언제인지 보고 캘린더에 등록해 줘", "주문 상태 알려 줘",
            "내 폰에서 인증 코드 찾아 줘", "다음 알람 알려 준 다음 메일 보내 줘",
            "배터리 상태 좋아?", "내 폰에서 최근에 받은 파일", "내일 첫 알람 몇 시야? 말고 다른 폰에서",
            "내 폰의 최근 검색 내역 알려 줘", "배터리 절약 모드 켜져 있어?", "내장 저장 공간 얼마나 남았어? 말고 워치 거",
            "내 폰에서 어제 온 문자 읽어 줘", "앱의 포인트 조회", "주문 내역 조회해 줘")
    }

    @Test fun ordinaryAdviceConnectorsAndReviewedActionsAreNotReads() {
        expect(null,
            "알람을 예약해 줘", "내 폰에서 알람을 예약해 줘", "배터리 수명 어떻게 늘려?",
            "시계 앱을 열어 줘", "알람 맞춰 줘", "내일 7시에 알람 설정해 주세요", "다음 알람 꺼 줘", "알람을 만들어 줘",
            "내 폰에서 배터리 설정 열어 줘", "배터리 오래 쓰는 법은?", "알람 어떻게 설정해?", "알람 몇 시로 맞추면 좋을까?",
            "내일 오전 7시 알람을 설정해 줘", "알람 앱을 열어 줘", "내일 알람 몇 시로 할까?", "몇 시에 알람 맞추는 게 좋아?",
            "내일 첫 알람 몇 시로 하면 좋겠어?", "내일 알람 몇 시에 맞추지?",
            "알람 시간 추천해 줘", "오늘 날씨 알려 줘", "웹에서 배터리 가격 검색해 줘", "가까운 충전소 길 안내해 줘",
            "메일 확인해 줘", "구글 캘린더에서 내일 일정 알려 줘", "  항목 Bébé 확인\n나머지는 그대로  ", "수정한 요청만 확인해 줘",
            "  월요일만\n확인  ", "제목도 알려 줘", "철자만 바꿔 줘", "")
    }

    @Test fun nativeWritesNeverSelectALegacySample() {
        expect(null, "내일 오전 7시 알람 맞춰 줘", "후면 손전등 켜 줘", "와이파이 켜 줘")
        expect(UNSUPPORTED, "다음 알람 시각 알려 주고 후면 손전등 켜 줘",
            "충전 중이야? 미디어 음량 5단계로 설정해 줘")
    }

    @Test fun decimalUnitsDoNotTurnSmallNonzeroVolumesIntoZero() {
        assertEquals("내부 저장 공간이 1.5 GB 남았어요.", storageText(1_500_000_000))
        assertEquals("내부 저장 공간이 15 MB 남았어요.", storageText(15_000_000))
        assertNull(storageText(-1))
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class AndroidPhoneFactsTest {
    private val app get() = RuntimeEnvironment.getApplication()
    private var instant = Instant.parse("2026-03-08T05:30:00Z")
    private var zone = ZoneId.of("America/New_York")

    private fun schedule(time: String) {
        val operation = checkNotNull(PendingIntent.getBroadcast(app, 7, Intent("private.alarm"), PendingIntent.FLAG_IMMUTABLE))
        val alarm = AlarmManager.AlarmClockInfo(Instant.parse(time).toEpochMilli(), operation)
        app.getSystemService(AlarmManager::class.java)!!.setAlarmClock(alarm, operation)
    }

    private fun read(query: PhoneQuery) = readPhoneFact(app, query) { instant.atZone(zone) }

    private fun answer(expected: String, fact: PhoneFact) {
        assertEquals(expected, fact.text)
        assertTrue(fact.speakable)
        assertTrue(fact.current())
    }

    private fun limited(fact: PhoneFact) {
        assertFalse(fact.speakable)
        assertTrue(fact.text, "확인할 수 없어요" in fact.text)
        assertFalse(fact.text, Regex("[0-9]|없습니다|없네요").containsMatchIn(fact.text))
    }

    @Test fun tomorrowStartsAtLocalMidnightEvenDuringSpringForward() {
        schedule("2026-03-09T04:15:00Z")
        val result = read(TOMORROW_ALARM)
        answer("Android의 다음 예약 알람은 내일 00:15예요.", result)
        limited(read(TODAY_ALARM))
        instant = Instant.parse("2026-03-09T03:59:59Z")
        assertTrue(result.current())
        instant = instant.plusSeconds(1)
        assertFalse(result.current())
    }

    @Test fun sameInstantHasDifferentLocalDaysAndChangingZoneInvalidatesDelivery() {
        schedule("2026-03-08T23:30:00Z")
        val result = read(TODAY_ALARM)
        answer("Android의 다음 예약 알람은 오늘 19:30예요.", result)
        limited(read(TOMORROW_ALARM))
        zone = ZoneId.of("Asia/Seoul")
        assertFalse(result.current())
        answer("Android의 다음 예약 알람은 내일 08:30예요.", read(TOMORROW_ALARM))
    }

    @Test fun minuteIsNotRoundedAndTriggerItselfExpiresTheAnswer() {
        schedule("2026-03-08T11:59:59Z")
        val result = read(NEXT_ALARM)
        answer("Android의 다음 예약 알람은 오늘 07:59예요.", result)
        instant = Instant.parse("2026-03-08T11:59:58.999Z")
        assertTrue(result.current())
        instant = instant.plusMillis(1)
        assertFalse(result.current())
        limited(read(NEXT_ALARM))
        instant = instant.plusSeconds(1)
        limited(read(NEXT_ALARM))
    }

    @Test fun laterDatesAreExplicitAndFreshnessNeverRequeriesAndroid() {
        schedule("2026-03-10T13:07:00Z")
        var samples = 0
        val counted = object : ContextWrapper(app) {
            override fun getSystemService(name: String): Any? {
                samples++
                return super.getSystemService(name)
            }
        }
        val result = readPhoneFact(counted, NEXT_ALARM) { instant.atZone(zone) }
        answer("Android의 다음 예약 알람은 2026년 3월 10일 09:07예요.", result)
        instant = instant.plusSeconds(1)
        assertTrue(result.current())
        assertEquals(1, samples)
    }

    @Test fun unavailableIsNotAnAbsenceClaim() {
        limited(readPhoneFact(app, NEXT_ALARM))
        var samples = 0
        val missing = object : ContextWrapper(app) {
            override fun getSystemService(name: String): Any? {
                samples++
                return null
            }
        }
        val denied = object : ContextWrapper(app) {
            override fun getSystemService(name: String): Any? {
                samples++
                throw SecurityException("private")
            }
        }
        limited(readPhoneFact(missing, NEXT_ALARM))
        assertEquals(1, samples)
        limited(readPhoneFact(denied, NEXT_ALARM))
        assertEquals(2, samples)
        limited(readPhoneFact(denied, UNSUPPORTED))
        assertEquals(2, samples)
    }

    @Test fun missingFieldsAndAbsentBatteryDoNotProvideDefaults() {
        app.sendStickyBroadcast(Intent(Intent.ACTION_BATTERY_CHANGED))
        limited(readPhoneFact(app, BATTERY))
        limited(readPhoneFact(app, CHARGING))
        app.sendStickyBroadcast(Intent(Intent.ACTION_BATTERY_CHANGED)
            .putExtra(BatteryManager.EXTRA_PRESENT, false)
            .putExtra(BatteryManager.EXTRA_LEVEL, 0)
            .putExtra(BatteryManager.EXTRA_SCALE, 100)
            .putExtra(BatteryManager.EXTRA_STATUS, BatteryManager.BATTERY_STATUS_FULL))
        limited(readPhoneFact(app, BATTERY))
        limited(readPhoneFact(app, CHARGING))
    }

    private fun battery(level: Int, scale: Int, status: Int) {
        app.sendStickyBroadcast(Intent(Intent.ACTION_BATTERY_CHANGED)
            .putExtra(BatteryManager.EXTRA_LEVEL, level)
            .putExtra(BatteryManager.EXTRA_SCALE, scale)
            .putExtra(BatteryManager.EXTRA_STATUS, status)
            .putExtra(BatteryManager.EXTRA_PLUGGED, BatteryManager.BATTERY_PLUGGED_USB))
    }

    @Test fun levelAndChargeAreValidatedIndependentlyOfEachOtherAndOfThePlug() {
        battery(37, 50, BatteryManager.BATTERY_STATUS_UNKNOWN)
        answer("배터리가 74% 남았어요.", readPhoneFact(app, BATTERY))
        limited(readPhoneFact(app, CHARGING))
        battery(0, 0, BatteryManager.BATTERY_STATUS_CHARGING)
        limited(readPhoneFact(app, BATTERY))
        answer("충전 중이에요.", readPhoneFact(app, CHARGING))
        battery(51, 50, BatteryManager.BATTERY_STATUS_FULL)
        limited(readPhoneFact(app, BATTERY))
        answer("충전이 완료됐어요.", readPhoneFact(app, CHARGING))
        for (status in listOf(BatteryManager.BATTERY_STATUS_DISCHARGING, BatteryManager.BATTERY_STATUS_NOT_CHARGING)) {
            battery(-1, 50, status)
            limited(readPhoneFact(app, BATTERY))
            answer("충전 중이 아니에요.", readPhoneFact(app, CHARGING))
        }
    }

    @Test fun onlyAvailableBlocksOnThePrivateVolumeCount() {
        // Distinct total, free and available counts in Robolectric's 4 KiB blocks.
        ShadowStatFs.registerStats(app.filesDir.absolutePath, 1_000_000, 600_000, 366_211)
        answer("내부 저장 공간이 1.5 GB 남았어요.", readPhoneFact(app, STORAGE))
    }
}
