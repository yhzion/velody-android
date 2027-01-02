package io.github.yhzion.velody.tasks

import android.app.AlarmManager
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.BatteryManager
import android.os.StatFs
import java.time.Instant
import java.time.ZonedDateTime
import java.time.format.DateTimeFormatter
import java.util.Locale

internal enum class PhoneQuery { NEXT_ALARM, TODAY_ALARM, TOMORROW_ALARM, BATTERY, CHARGING, STORAGE, UNSUPPORTED }

internal class PhoneFact(val text: String, val speakable: Boolean, val current: () -> Boolean = { true })

// Only a whole question in the local grammar can authorize a sample. In particular, don't
// remove an unknown device, a second clause or an alarm qualifier to make a question fit.
private val wake = Regex("^(?:(?:하이|헤이|안녕|저기|야)?[,，]?벨로디(?:야|님)?[,，.!?:~]*(?:혹시[,，]?)?|혹시[,，]?)")
private const val PLEASE = "(?:줘요?|주세요|줄래요?|주실래요?|주시겠어요|(?:줄|주실)수있(?:어요?|나요|을까요?)|주십시오)"
private val request = Regex(
    "(?:좀)?(?:(?:알려|확인해|조회해|보여|말해|가르쳐|읽어)$PLEASE?|알수있(?:어요?|나요|을까요?)|확인|조회|부탁해요?)$"
)
private const val PART = "(?:은|는|이|가|을|를|의|만|도)?"
private const val IS = "(?:이?야|이?니|이?냐|이?지요?|이?죠|인가요?|인지요?|일까요?|이에요|예요|에요|입니까|더라|였지|였더라|요)?"
private const val VERB = "(?:어요?|니|냐|나요?|지요?|죠|는지요?|을까요?|습니까|더라|던가요?)"
private const val NOW = "(?:지금|현재)?"
private const val PHONE = "(?:휴대폰|핸드폰|스마트폰|폰|휴대전화|전화기|기기)"
private const val HERE = "(?:$NOW(?:내|제|이)?$PHONE(?:에서(?:는)?|에(?:는)?|의|엔|은|는|이|가|으로)?[,，]?$NOW|지금|현재)"
private val localPrefix = Regex("^$HERE")

private const val CLOCK = "(?:시계(?:앱|어플)?(?:의|에서(?:는)?|에|엔)?)?"
private const val SET = "(?:(?:예약|설정|등록)(?:된|한)|(?:맞춰|설정해|해)(?:둔|놓은)|맞춘|맞춰진|맞춰져있는|설정돼있는)?"
private const val NEXT = "(?:다음(?:(?:에|으로)(?:울리는|울릴)|번)?|첫(?:번째)?|가장가까운|제일빠른|가장빠른|" +
    "(?:제일먼저|가장먼저|맨먼저|첫번째로)(?:울릴|울리는))"
private const val RINGS = "(?:울려요?|울리(?:니|나요?|지요?|죠|는지요?|냐)|울릴까요?|(?:울리는거|울릴거|울릴예정)$IS)"
private const val SCHEDULED = "(?:있|맞췄|맞춰(?:놨|뒀|져있)|해놨|해뒀|잡혀있|(?:울리게)?(?:돼|되어)있|" +
    "(?:설정|예약|등록)(?:했|됐|해놨|해뒀|돼있|되어있))$VERB"
private const val WHEN = "(?:언제|몇시(?:몇분)?)(?:$IS|(?:에|로)?(?:$RINGS|$SCHEDULED))"
private const val ALARM_INFO = "(?:$WHEN|$SCHEDULED|(?:시간|시각)$PART(?:$WHEN|뭐$IS|어떻게돼요?)?)"
private val alarm = Regex(
    "$CLOCK(?:(?:내가|제가|나)?(오늘|내일)(?:은|의|에)?$HERE?$CLOCK)?(?:내가|제가|나|내|제)?$SET" +
        "(?:$NEXT${SET}알람$PART(?:$ALARM_INFO|뭐$IS)?|알람$PART$ALARM_INFO|" +
        "(?:언제|몇시)에?(?:$NEXT)?알람$PART(?:$RINGS|$SCHEDULED))"
)

private const val LEFT = "(?:남아요?|남(?:았|아있)$VERB|남은거$IS)"
private const val PERCENT = "(?:몇(?:퍼센트|프로|퍼|%)|얼마나?|어느정도)(?:정도)?(?:$LEFT|돼요?|$IS)"
private const val CELL = "(?:배터리|밧데리)"
private val battery = Regex("(?:내|제)?(?:남은)?$CELL$PART$NOW(?:(?:잔량|잔여량|남은양|퍼센트)$PART(?:$PERCENT)?|$PERCENT)")
private val batteryRequest = Regex("(?:내|제)?(?:남은)?$CELL$PART")
private val charging = Regex(
    "(?:$CELL$PART)?$NOW(?:완충(?:됐|되었)$VERB|충전$PART(?:(?:되는)?중(?:$IS|맞아요?)|(?:되고있|하고있|중에있)$VERB|" +
        "돼요?|되(?:니|나요?|는지|죠)|(?:여부|상태)$PART(?:어떻게돼요?)?))"
)
private const val SPACE = "(?:(?:내장|내부)?(?:저장공간|저장용량|저장소|스토리지)|(?:내장|내부)(?:메모리|용량))"
private const val SIZE = "(?:얼마나?|어느정도|몇(?:기가(?:바이트)?|GB))"
private val storage = Regex(
    "(?:내|제)?(?:$SPACE$PART$NOW$SIZE(?:정도)?$LEFT|" +
        "(?:(?:남은|여유|잔여|사용가능한)$SPACE|$SPACE$PART(?:남은공간|남은용량|여유공간|잔여량))$PART(?:$SIZE(?:돼요?|$IS))?)",
    RegexOption.IGNORE_CASE
)

// Outside the grammar these cues only reserve a request (no handoff), never select a source.
private val topic = Regex(
    "알람|$CELL|충전(?!소)|완충|$SPACE|남은(?:용량|공간)|빈공간|디스크공간|용량.*(?:남았|남아|여유)|배송|택배|부재중|통화(?:기록|내역)|" +
        "알림|잔액|잔고|(?:거래|결제)내역|주문(?:내역|상태|현황|조회)|타이머"
)
private val target = Regex("$PHONE|워치|시계|앱|어플|카톡|카카오톡|쿠팡|토스|갤러리|문자|메시지|블루투스|와이파이|걸음수")
private val read = Regex(
    "알려|확인|조회|보여|읽어|말해|알아봐|찾아$PLEASE|봐줘|보고|몇|언제|얼마|어디|뭐|무엇|어때|남았|는지|인지|" +
        "중(?:이야|인가|이니|이에요)|(?<!수)(?:있|없)(?:어|나|니|지|으면)"
)
// Match the imperative, not a modifier such as '꺼 둔' or '맞춰 놓은' in a row query.
private val change = Regex(
    "(?:열어|열기|열자|띄워|켜|꺼|끄기|만들어|맞춰|바꿔|지워|보내|미뤄|울려|" +
        "(?:실행|해제|취소|추가|등록|예약|설정|변경|삭제|저장|정리|주문|절약)해?)(?:$PLEASE|부탁해요?)?$"
)
private val appData = Regex("메일|캘린더|달력|일정|수신함|아웃룩")
private val ordinary = Regex(
    "추천|방법|요령|는법|오래쓰|아끼|늘리려|수명늘|어떻게(?:해|설정|맞|바꾸|켜|끄|늘|아껴)|" +
        "(?:맞추|설정하|해놓)(?:면|는게|는것|지)|맞출까|맞춰야|설정할까|몇시(?:에|로)?할까|하면좋|좋을까|" +
        "검색(?:해|$)|웹에서|인터넷에서|길찾|길안내|경로안내|날씨|메일|캘린더"
)
private val joinedRead = Regex(
    "(?:알려|확인하?|확인해|보여|조회하?|조회해|읽어|말해)(?:주고|주면서|준(?:뒤|다음)|고|서|후)|" +
        "(?:인지|는지)(?:보고|확인)|(?:야|니|어|줘|요|지)(?:[?？!,，].+|그리고)"
)
private val detail = Regex("목록|상태|기록|내역|현황|정보|시각|시간|사진|파일|메시지|번호|이름|버전|모델|걸음수")

internal fun phoneQuery(text: String): PhoneQuery? {
    val phrase = wake.replaceFirst(text.filterNot(Char::isWhitespace).trimEnd('?', '!', '.', '？', '！', '。', '~'), "")
    val subject = request.replaceFirst(phrase, "")
    val local = localPrefix.replaceFirst(subject, "")
    alarm.matchEntire(local)?.let {
        return when (it.groupValues[1]) {
            "오늘" -> PhoneQuery.TODAY_ALARM
            "내일" -> PhoneQuery.TOMORROW_ALARM
            else -> PhoneQuery.NEXT_ALARM
        }
    }
    if (battery.matches(local) || (subject != phrase && batteryRequest.matches(local))) return PhoneQuery.BATTERY
    if (charging.matches(local)) return PhoneQuery.CHARGING
    if (storage.matches(local)) return PhoneQuery.STORAGE

    val known = topic.containsMatchIn(phrase)
    if (!known && !target.containsMatchIn(phrase)) return null
    if (joinedRead.containsMatchIn(phrase)) return PhoneQuery.UNSUPPORTED
    if (appData.containsMatchIn(phrase) && read.containsMatchIn(phrase)) return PhoneQuery.UNSUPPORTED
    if (ordinary.containsMatchIn(phrase)) return null
    if (read.containsMatchIn(phrase)) return PhoneQuery.UNSUPPORTED
    if (change.containsMatchIn(phrase)) return null
    return if (known || detail.containsMatchIn(phrase) || text.trimEnd().endsWith('?')) {
        PhoneQuery.UNSUPPORTED
    } else null
}

internal fun readPhoneFact(context: Context, query: PhoneQuery): PhoneFact =
    readPhoneFact(context, query, ZonedDateTime::now)

// Sample once on the worker. The delivery check must not do another Android service call.
internal fun readPhoneFact(context: Context, query: PhoneQuery, now: () -> ZonedDateTime): PhoneFact {
    val answer = try {
        when (query) {
            PhoneQuery.NEXT_ALARM, PhoneQuery.TODAY_ALARM, PhoneQuery.TOMORROW_ALARM -> {
                val trigger = context.getSystemService(AlarmManager::class.java)?.nextAlarmClock?.triggerTime
                return alarmFact(query, trigger, now)
            }
            PhoneQuery.BATTERY, PhoneQuery.CHARGING -> {
                val state = context.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
                state?.let { batteryText(it, query) }
            }
            PhoneQuery.STORAGE -> storageText(StatFs(context.filesDir.absolutePath).availableBytes)
            PhoneQuery.UNSUPPORTED -> return PhoneFact("이 폰에서는 그 정보를 직접 확인할 수 없어요.", false)
        }
    } catch (_: RuntimeException) {
        // Missing or denied system service, malformed sticky extras or inaccessible volume.
        null
    }
    return if (answer == null) PhoneFact("지금은 이 폰에서 확인할 수 없어요.", false) else PhoneFact(answer, true)
}

private val minute = DateTimeFormatter.ofPattern("HH:mm", Locale.ROOT)

private fun alarmFact(query: PhoneQuery, trigger: Long?, now: () -> ZonedDateTime): PhoneFact {
    val sampled = now()
    val at = trigger?.let { Instant.ofEpochMilli(it).atZone(sampled.zone) }
    if (at == null || !at.isAfter(sampled)) return PhoneFact("Android의 다음 예약 알람을 확인할 수 없어요.", false)
    val today = sampled.toLocalDate()
    val date = at.toLocalDate()
    val tomorrow = today.plusDays(1)
    val current = {
        val delivery = now()
        delivery.zone == sampled.zone && delivery.toLocalDate() == today &&
            !delivery.isBefore(sampled) && delivery.isBefore(at)
    }
    if ((query == PhoneQuery.TODAY_ALARM && date != today) || (query == PhoneQuery.TOMORROW_ALARM && date != tomorrow)) {
        val requested = if (query == PhoneQuery.TODAY_ALARM) "오늘" else "내일"
        return PhoneFact("Android의 다음 예약 알람만으로는 $requested 알람을 확인할 수 없어요.", false, current)
    }
    val day = when (date) {
        today -> "오늘"
        tomorrow -> "내일"
        else -> "${date.year}년 ${date.monthValue}월 ${date.dayOfMonth}일"
    }
    return PhoneFact("Android의 다음 예약 알람은 $day ${minute.format(at)}예요.", true, current)
}

private fun batteryText(state: Intent, query: PhoneQuery): String? {
    if (!state.getBooleanExtra(BatteryManager.EXTRA_PRESENT, true)) return null
    if (query == PhoneQuery.CHARGING) {
        return when (state.getIntExtra(BatteryManager.EXTRA_STATUS, BatteryManager.BATTERY_STATUS_UNKNOWN)) {
            BatteryManager.BATTERY_STATUS_CHARGING -> "충전 중이에요."
            BatteryManager.BATTERY_STATUS_FULL -> "충전이 완료됐어요."
            BatteryManager.BATTERY_STATUS_DISCHARGING, BatteryManager.BATTERY_STATUS_NOT_CHARGING -> "충전 중이 아니에요."
            else -> null
        }
    }
    val level = state.getIntExtra(BatteryManager.EXTRA_LEVEL, -1)
    val scale = state.getIntExtra(BatteryManager.EXTRA_SCALE, -1)
    if (scale <= 0 || level !in 0..scale) return null
    return "배터리가 ${100L * level / scale}% 남았어요."
}

internal fun storageText(bytes: Long): String? {
    if (bytes < 0) return null
    val space = when {
        bytes < 1_000_000 -> "$bytes 바이트"
        bytes < 1_000_000_000 -> "${bytes / 1_000_000} MB"
        else -> String.format(Locale.ROOT, "%.1f GB", bytes / 1_000_000_000.0)
    }
    return "내부 저장 공간이 $space 남았어요."
}
