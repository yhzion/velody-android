package io.github.yhzion.velody.tasks

import io.github.yhzion.velody.tasks.PhoneArgs as A
import java.time.DateTimeException
import java.time.LocalDate
import java.time.ZoneId
import java.time.ZonedDateTime

// Only the caller holding the original, eligible, directed microphone transcript may use
// this grammar. No corrected text, lookup, model, tool ID or gateway command entry point.
internal object PhoneCommandParser {
    private const val ID = "([1-9][0-9]{0,8})"
    private const val VALUE = "(0|[1-9][0-9]{0,5})"
    private const val WORD = "([가-힣A-Za-z0-9]{1,40}?)"
    private const val FILE = "([가-힣A-Za-z0-9_-]{1,48}\\.txt)"
    private const val PHOTO = "([가-힣A-Za-z0-9_-]{1,48}\\.jpg)"
    private const val NUMBER = "(\\+[1-9][0-9]{7,14}|[0-9]{8,15})"
    private const val DAY = "(?:오늘|내일|[1-9][0-9]{3}년 *[0-9]{1,2}월 *[0-9]{1,2}일)"
    private const val DATE = "$DAY(?: *한국 *시각)?"
    private const val AT = "($DATE *(?:오전|오후)? *[0-9]{1,2}시(?: *[0-9]{1,2}분)?)"
    private const val DURATION = "$VALUE *(초|분|시간)"
    private const val ASK = "(?:을|를|은|는)? *(?:좀 *)?(?:알려|확인해|읽어|보여)"
    private const val SET = "(?:으)?로 *(?:설정해|바꿔|변경해)"
    private const val PLEASE = " *(?:줘요?|주세요|줄래요?|주시겠어요)"
    private const val SWITCH = "(?:을|를)? *(켜|꺼)"
    private const val TO = "(?:으로|로)"
    // Multi-word payloads require explicit delimiters. Keep case and spacing exactly;
    // never normalize a recipient number, filename, name or message by deleting spaces.
    private const val TEXT = "([가-힣A-Za-z0-9]{1,80}?|\"[가-힣A-Za-z0-9](?:[가-힣A-Za-z0-9 ]{0,158}[가-힣A-Za-z0-9])?\")"
    private val prefix = Regex("^(?:(?:(?:하이|헤이) *)?벨로디(?:야|님)?[,，!]? *)?(?:(?:내|이|제) *(?:폰|휴대폰)에서 *)?")
    private val joined = Regex(
        "그리고|또는|아니면|아니고|말고|대신|그다음|다음으로|하지마|주지마|취소하고|" +
            "(?:해|켜|꺼|알려|걸어|읽어|보내|지워|바꿔|줘|주세?요)(?:줘|주고|고|서|준뒤|준다음)|" +
            "(?:하고|한뒤|한다음|한후|하면|했으면|면서|거나|든지|주세요|줄래|줘|승인|실행해|보내|걸어)|" +
            "^(?:모든|전부|전체|아무|아무거나|이|그|저|그거|이거|저거|그것|저것|다른|첫번째|마지막|최근|다음|오늘|내일|어제)$"
    )
    private val dateParts = Regex("([1-9][0-9]{3})년([0-9]{1,2})월([0-9]{1,2})일")
    private val timeParts = Regex("($DATE) *(오전|오후)? *([0-9]{1,2})시(?: *([0-9]{1,2})분)?")
    private val seoul = ZoneId.of("Asia/Seoul")

    private class Rule(val pattern: Regex, val dateOnly: Boolean, val match: (List<String>, ZonedDateTime) -> PhoneCommand?)
    private val rules = buildList<Rule> {
        addControls()
        addSchedules()
        addRecords()
        addServices()
        addExclusions()
    }

    // A compound, negated or underspecified device action is not an ordinary planner request.
    private val privateAction = Regex(
        "연락처|주소록|손전등|앱전용파일|허용한폴더|자료제공자|수신문자|문자(?:를)?(?:보내|전송|작성)|" +
            "전화(?:를)?(?:걸|해)|전화번호|긴급번호|[0-9]번회선|유심상태|이동통신회선|기상알람|타이머|" +
            "알람(?:을)?(?:맞춰|설정|예약|등록|취소|변경|추가|삭제|해제|꺼|켜|지워|바꿔|미뤄|만들어)|" +
            "기본시계앱|개인캘린더|일정의알림|반복일정인스턴스|" +
            "하루동안의일정목록|화면자동꺼짐|화면밝기|접근성(?:사용|서비스)|비행기모드|기본네트워크|" +
            "와이파이|블루투스|모바일데이터|NFC|핫스팟|미디어(?:음량|볼륨|음소거|세션)|재생세션|음량.*(?:설정|변경)|" +
            "벨소리모드|방해금지|오디오포커스|진동장치|휴대전화진동|이앱의|이앱이|이앱에|현재앱창|" +
            "체중기록|알림채널|알림접근|배경화면|밝기센서|대략적인위치|위젯|연습기록함수|기본앱역할|" +
            "보안설정|전역설정|다른앱|문서선택창|저장위치선택창|기본문자앱|승인(?:해|합니다|한다고)|휴대폰작업승인"
    )
    private val search = Regex("^(?:웹|인터넷)에서(.+?)(?:검색해|찾아봐|찾아|알려)$PLEASE[.!?？！。]*$")
    private val destination = Regex(NUMBER)

    fun ordinaryNumber(number: String) = destination.matches(number)

    fun reserved(original: String): Boolean {
        val text = prefix.replaceFirst(original.trim(), "").filterNot { it.isWhitespace() }
        val topic = search.matchEntire(text)?.groupValues?.get(1)
        if (topic != null && !joined.containsMatchIn(topic) && !destination.containsMatchIn(topic)) return false
        return privateAction.containsMatchIn(text) || destination.containsMatchIn(text)
    }

    fun parse(original: String, now: ZonedDateTime = ZonedDateTime.now()): PhoneCommand? {
        if (original.length !in 1..1600 || original.any { it.isISOControl() }) return null
        val phrase = prefix.replaceFirst(original.trim(' ').trimEnd('.', '!', '?', '？', '！', '。'), "")
        var result: PhoneCommand? = null
        for (rule in rules) {
            val match = rule.pattern.matchEntire(phrase) ?: continue
            if (result != null) return null
            val groups = match.groupValues
            for (i in 1 until groups.size) {
                if (!rule.dateOnly && joined.containsMatchIn(groups[i].replace(" ", ""))) return null
            }
            result = rule.match(groups, now) ?: return null
        }
        return result
    }

    private fun MutableList<Rule>.rule(pattern: String, dateOnly: Boolean = false, match: (List<String>, ZonedDateTime) -> PhoneCommand?) {
        add(Rule(Regex("$pattern$PLEASE"), dateOnly, match))
    }

    private fun command(id: String, target: String, args: A = A.None, action: String? = null) =
        PhoneCommand(checkNotNull(PhoneToolCatalog[id]), args, target, action?.let { "$target $it. 진행할까요?" })

    private fun MutableList<Rule>.read(id: String, target: String, args: A = A.None) {
        rule(target.replace(" ", " *") + ASK) { _, _ -> command(id, target, args) }
    }

    private fun MutableList<Rule>.fixed(id: String, target: String, verb: String, action: String, args: A = A.None) {
        rule(target.replace(" ", " *") + " *" + verb.replace(" ", " *")) { _, _ -> command(id, target, args, action) }
    }

    private fun MutableList<Rule>.addControls() {
        read("system.get", "화면 자동 꺼짐 시간", A.Setting(A.Key.SCREEN_OFF_TIMEOUT))
        rule("화면 *자동 *꺼짐 *시간 *$VALUE *초$SET") { g, _ ->
            val seconds = g[1].toInt().takeIf { it in 1..86400 } ?: return@rule null
            command("system.put", "화면 자동 꺼짐 시간", A.Put(A.Key.SCREEN_OFF_TIMEOUT, seconds * 1000), "${seconds}초로 설정합니다")
        }
        read("brightness.read", "시스템 화면 밝기", A.Setting(A.Key.SCREEN_BRIGHTNESS))
        rule("시스템 *화면 *밝기 *$VALUE$SET") { g, _ ->
            val value = g[1].toInt().takeIf { it in 1..255 } ?: return@rule null
            command("brightness.write", "시스템 화면 밝기", A.Put(A.Key.SCREEN_BRIGHTNESS, value), "${value}로 설정합니다")
        }
        read("secure.get", "접근성 사용 설정", A.Setting(A.Key.ACCESSIBILITY_ENABLED))
        read("global.get", "비행기 모드 설정", A.Setting(A.Key.AIRPLANE_MODE_ON))
        read("network.active", "현재 기본 네트워크")
        read("network.links", "기본 네트워크 연결 속성")
        read("network.capabilities", "기본 네트워크 전송 방식과 기능")
        rule("이 *앱의 *와이파이 *연결 *요청 *$ID *번 *$VALUE *초 *동안 *등록해") { g, _ ->
            val seconds = g[2].toInt().takeIf { it in 1..300 } ?: return@rule null
            command("network.request", "이 앱의 와이파이 연결 요청 ${g[1]}번", A.Network(g[1].toInt(), seconds * 1000), "${seconds}초 동안 등록합니다")
        }
        rule("이 *앱의 *와이파이 *연결 *요청 *$ID *번 *해제해") { g, _ ->
            command("network.release", "이 앱의 와이파이 연결 요청 ${g[1]}번", A.Request(g[1].toInt()), "해제합니다")
        }
        read("wifi.state", "와이파이 상태")
        read("bluetooth.state", "블루투스 상태")
        read("bluetooth.bonds", "페어링한 블루투스 기기 목록")
        read("nfc.enabled", "NFC 사용 여부")
        rule("$ID *번 *회선의 *이동통신 *서비스 *상태$ASK") { g, _ ->
            command("cellular.service", "${g[1]}번 회선의 이동통신 서비스 상태", A.Line(g[1].toInt()))
        }
        read("volume.get", "미디어 음량", A.Music)
        rule("미디어 *(?:음량|볼륨) *$VALUE *단계$SET") { g, _ ->
            val level = g[1].toInt().takeIf { it <= 100 } ?: return@rule null
            command("volume.set", "미디어 음량", A.Volume(level), "${level}단계로 설정합니다")
        }
        read("mute.get", "미디어 음소거", A.Music)
        fixed("mute.set", "미디어 음소거", "(?:설정해|켜)", "설정합니다", A.Mute(true))
        fixed("mute.set", "미디어 음소거", "(?:해제해|꺼)", "해제합니다", A.Mute(false))
        read("ringer.get", "벨소리 모드")
        for ((label, mode) in listOf("진동" to A.RingMode.VIBRATE, "소리" to A.RingMode.NORMAL, "무음" to A.RingMode.SILENT)) {
            rule("벨소리 *모드 *$label$SET") { _, _ -> command("ringer.set", "벨소리 모드", A.Ringer(mode), "$label 모드로 설정합니다") }
        }
        read("dnd.get", "현재 방해 금지 필터")
        fixed("dnd.set", "이 앱의 방해 금지 모드", "우선순위 알림만 허용하도록 설정해", "우선순위 알림만 허용하도록 설정합니다", A.Priority)
        read("torch.get", "후면 손전등 상태")
        read("torch.get", "손전등 상태")
        rule("(?:후면 *)?손전등$SWITCH") { g, _ ->
            val on = g[1] == "켜"
            command("torch.set", "후면 손전등", A.Torch(on), if (on) "켭니다" else "끕니다")
        }
        fixed("focus.obtain", "이 앱의 안내 음성용 오디오 포커스", "일시적으로 요청해", "일시적으로 요청합니다", A.TransientFocus)
        fixed("focus.release", "이 앱의 안내 음성용 오디오 포커스", "반납해", "반납합니다")
        read("vibrator.state", "진동 장치 지원 여부")
        rule("휴대전화 *진동 *$VALUE *밀리초 *동안 *울려") { g, _ ->
            val ms = g[1].toInt().takeIf { it in 1..10000 } ?: return@rule null
            command("vibrator.vibrate", "휴대전화 진동", A.Vibration(ms), "${ms}밀리초 동안 울립니다")
        }
        fixed("vibrator.cancel", "이 앱의 진동", "중지해", "중지합니다")
        read("display.list", "이 앱에서 볼 수 있는 디스플레이 목록")
        read("window.metrics", "현재 앱 창 크기")
        read("window.brightness", "현재 앱 창 밝기")
        rule("현재 *앱 *창 *밝기 *$VALUE *(?:퍼센트|%)$SET") { g, _ ->
            val percent = g[1].toInt().takeIf { it <= 100 } ?: return@rule null
            command("window.brightnessSet", "현재 앱 창 밝기", A.Brightness(percent / 100f), "${percent}퍼센트로 설정합니다")
        }
        fixed("flags.set", "현재 앱 창의 화면 켜짐 유지", "설정해", "설정합니다", A.KeepScreenOn)
        fixed("flags.clear", "현재 앱 창의 화면 켜짐 유지", "해제해", "해제합니다", A.KeepScreenOn)
        rule("이 *앱의 *CPU *절전 *방지 *$VALUE *초 *동안 *설정해") { g, _ ->
            val seconds = g[1].toInt().takeIf { it in 1..300 } ?: return@rule null
            command("wake.acquire", "이 앱의 CPU 절전 방지", A.Wake(seconds * 1000), "${seconds}초 동안 설정합니다")
        }
        fixed("wake.release", "이 앱의 CPU 절전 방지", "해제해", "해제합니다")
        read("media.sessions", "접근 가능한 미디어 세션 목록")
        read("media.state", "선택한 재생 세션 상태")
        fixed("media.play", "선택한 미디어 세션", "재생해", "재생합니다")
        fixed("media.pause", "선택한 미디어 세션", "일시 정지해", "일시 정지합니다")
        fixed("media.skip", "선택한 미디어 세션", "다음 곡으로 옮겨", "다음 곡으로 옮깁니다")
        rule("선택한 *미디어 *세션 *$VALUE *초 *지점으로 *옮겨") { g, _ ->
            command("media.seek", "선택한 미디어 세션", A.Seek(g[1].toInt() * 1000), "${g[1]}초 지점으로 옮깁니다")
        }
    }

    private fun day(text: String, now: ZonedDateTime): LocalDate? {
        val date = text.replace(" ", "").removeSuffix("한국시각")
        val today = now.withZoneSameInstant(zone(text, now)).toLocalDate()
        if (date == "오늘") return today
        if (date == "내일") return today.plusDays(1)
        val g = dateParts.matchEntire(date)?.groupValues ?: return null
        return try {
            LocalDate.of(g[1].toInt(), g[2].toInt(), g[3].toInt())
        } catch (_: DateTimeException) {
            null
        }
    }

    private fun zone(text: String, now: ZonedDateTime) = if ("한국" in text) seoul else now.zone

    private fun at(text: String, now: ZonedDateTime): ZonedDateTime? {
        val g = timeParts.matchEntire(text)?.groupValues ?: return null
        val date = day(g[1], now) ?: return null
        val hour = g[3].toInt()
        val minute = g[4].toIntOrNull() ?: 0
        if (minute > 59 || hour > 23 || g[2].isNotEmpty() && hour !in 1..12) return null
        val local = date.atTime(when (g[2]) {
            "오전" -> hour % 12
            "오후" -> hour % 12 + 12
            else -> hour
        }, minute)
        val zone = zone(text, now)
        val offset = zone.rules.getValidOffsets(local).singleOrNull() ?: return null
        return ZonedDateTime.ofStrict(local, offset, zone)
    }

    private fun spoken(time: ZonedDateTime): String {
        val zone = if (time.zone == seoul) "한국 시각" else "이 폰의 현지 시각"
        return "${time.year}년 ${time.monthValue}월 ${time.dayOfMonth}일 $zone ${time.hour}시 ${time.minute}분"
    }

    private fun alarm(id: Int?, text: String, change: Boolean, now: ZonedDateTime): PhoneCommand? {
        val time = at(text, now)?.takeIf { it.isAfter(now) } ?: return null
        val target = if (id == null) "이 앱의 새 기상 알람" else "이 앱의 기상 알람 ${id}번"
        val verb = if (change) "변경" else "등록"
        return command(if (change) "alarm.change" else "alarm.create", target, A.Alarm(id, time), "${spoken(time)}으로 ${verb}합니다")
    }

    private fun timer(id: Int?, value: String, unit: String, change: Boolean): PhoneCommand? {
        val seconds = value.toLong() * when (unit) { "시간" -> 3600; "분" -> 60; else -> 1 }
        if (seconds !in 1L..86400L) return null
        val target = if (id == null) "이 앱의 새 요리 타이머" else "이 앱의 요리 타이머 ${id}번"
        val verb = if (change) "변경" else "등록"
        return command(if (change) "timer.change" else "timer.create", target, A.Timer(id, seconds.toInt()), "$value$unit 후에 울리도록 ${verb}합니다")
    }

    private fun MutableList<Rule>.addSchedules() {
        read("alarm.next", "다음 알람 시각")
        read("alarm.list", "이 앱의 기상 알람 목록", A.Schedules(A.Kind.ALARM))
        read("timer.list", "이 앱의 요리 타이머 목록", A.Schedules(A.Kind.TIMER))
        rule("이 *앱의 *기상 *알람 *$ID *번 *$AT$TO *(등록해|변경해)") { g, now ->
            alarm(g[1].toInt(), g[2], g[3] == "변경해", now)
        }
        rule("$AT(?:에)? *알람(?:을)? *(?:맞춰|설정해|등록해)") { g, now -> alarm(null, g[1], false, now) }
        rule("이 *앱의 *기상 *알람 *$ID *번 *취소해") { g, _ ->
            command("alarm.cancel", "이 앱의 기상 알람 ${g[1]}번", A.ScheduleId(g[1].toInt()), "취소합니다")
        }
        rule("이 *앱의 *요리 *타이머 *$ID *번 *$DURATION$TO *(등록해|변경해)") { g, _ ->
            timer(g[1].toInt(), g[2], g[3], g[4] == "변경해")
        }
        rule("$DURATION *타이머(?:를)? *(?:맞춰|설정해|등록해|시작해)") { g, _ -> timer(null, g[1], g[2], false) }
        rule("이 *앱의 *요리 *타이머 *$ID *번 *취소해") { g, _ ->
            command("timer.cancel", "이 앱의 요리 타이머 ${g[1]}번", A.ScheduleId(g[1].toInt()), "취소합니다")
        }
        rule("개인 *캘린더의 +$WORD +일정 *${AT}부터 *(한|[1-9]|1[0-9]|2[0-4]) *시간 *동안 *등록해") { g, now ->
            val start = at(g[2], now) ?: return@rule null
            val hours = g[3].toLongOrNull() ?: 1L
            val end = start.plusHours(hours)
            if (start.offset != end.offset) return@rule null
            command("event.create", "개인 캘린더의 ${g[1]} 일정", A.CreateEvent(g[1], start, end), "${spoken(start)}부터 ${hours}시간 동안 등록합니다")
        }
        rule("($DATE) *하루 *동안의 *일정 *목록$ASK", dateOnly = true) { g, now ->
            val date = day(g[1], now) ?: return@rule null
            val zone = zone(g[1], now)
            val start = date.atStartOfDay(zone)
            val end = date.plusDays(1).atStartOfDay(zone)
            if (start.toLocalDate() != date) return@rule null
            command("instances.read", "${g[1]} 하루 동안의 일정 목록", A.CalendarRange(start, end))
        }
    }

    // Reluctant word captures leave the complete particle (으로, 이라는) outside
    // the value. Quote a literal ending in the same syllable as the particle.
    private fun payload(raw: String) = raw.removeSurrounding("\"")

    private fun MutableList<Rule>.record(
        family: String, pattern: String, target: (String) -> String, select: (String) -> A,
        create: ((String) -> A)? = null, rename: ((String, String) -> A)? = null,
    ) {
        rule("$pattern$ASK") { g, _ -> command("$family.read", target(g[1]), select(g[1])) }
        rule("$pattern *삭제해") { g, _ -> command("$family.delete", target(g[1]), select(g[1]), "삭제합니다") }
        if (create != null) rule("$pattern *생성해") { g, _ ->
            val action = when (family) {
                "mediaStore" -> "앱 예시 이미지로 생성합니다"
                "document" -> "빈 텍스트 문서로 생성합니다"
                else -> "생성합니다"
            }
            command("$family.create", target(g[1]), create(g[1]), action)
        }
        if (rename != null) rule("$pattern *값을 +$WORD$TO *변경해") { g, _ ->
            val field = if (family == "event" || family == "provider") "제목" else "이름"
            command("$family.edit", target(g[1]), rename(g[1], g[2]), "$field 변경, 새 값은 ${g[2]}입니다")
        }
    }

    private fun MutableList<Rule>.addRecords() {
        val file = "앱 *전용 *파일 +$FILE"
        record("file", file, { "앱 전용 파일 $it" }, A::FileName)
        for ((key, label) in listOf("create" to "내용을", "edit" to "값을")) {
            val verb = if (key == "create") "저장" else "변경"
            rule("$file *$label +$TEXT$TO *${verb}해") { g, _ ->
                val text = payload(g[2])
                command("file.$key", "앱 전용 파일 ${g[1]}", A.FileText(g[1], text), "내용을 ‘$text’로 ${verb}합니다")
            }
        }
        val photo = "이 *앱이 *만든 *사진 +$PHOTO"
        record("mediaStore", photo, { "이 앱이 만든 사진 $it" }, A::Image, A::CreateImage)
        rule("$photo *이름을 +${PHOTO}로 *변경해") { g, _ ->
            command("mediaStore.edit", "이 앱이 만든 사진 ${g[1]}", A.RenameImage(g[1], g[2]), "이름을 ${g[2]}로 변경합니다")
        }
        record("contact", "주소록의 +$WORD +연락처", { "주소록의 $it 연락처" }, A::Contact, A::Contact, A::RenameContact)
        record("event", "개인 *캘린더의 +$WORD +일정", { "개인 캘린더의 $it 일정" }, A::Event, rename = A::RenameEvent)
        val reminder = "$WORD +일정의 *알림"
        record("reminder", reminder, { "$it 일정의 알림" }, A::Reminder)
        rule("$reminder *$VALUE *분 *전으로 *(등록|변경)해") { g, _ ->
            val minutes = g[2].toInt().takeIf { it in 0..40320 } ?: return@rule null
            val id = if (g[3] == "등록") "reminder.create" else "reminder.edit"
            command(id, "${g[1]} 일정의 알림", A.ReminderTime(g[1], minutes), "${minutes}분 전으로 ${g[3]}합니다")
        }
        record("document", "접근을 *허용한 *폴더의 +$WORD +문서", { "접근을 허용한 폴더의 $it 문서" }, A::Document, A::CreateDocument, A::RenameDocument)
        record("provider", "허용된 *자료 *제공자의 +$WORD +항목", { "허용된 자료 제공자의 $it 항목" }, A::Item, A::Item, A::RenameItem)
        val weight = "이 *앱의 +$WORD +체중 *기록"
        record("health", weight, { "이 앱의 $it 체중 기록" }, A::WeightRecord)
        rule("$weight *$AT *값으로 *$VALUE *킬로그램을 *기록해") { g, now ->
            val time = at(g[2], now)?.takeUnless { it.isAfter(now) } ?: return@rule null
            val kg = g[3].toInt().takeIf { it in 1..1000 } ?: return@rule null
            command("health.create", "이 앱의 ${g[1]} 체중 기록", A.CreateWeight(g[1], time, kg), "${spoken(time)} 값으로 ${kg}킬로그램을 기록합니다")
        }
        rule("$weight *$VALUE *킬로그램으로 *변경해") { g, _ ->
            val kg = g[2].toInt().takeIf { it in 1..1000 } ?: return@rule null
            command("health.edit", "이 앱의 ${g[1]} 체중 기록", A.Weight(g[1], kg), "${kg}킬로그램으로 변경합니다")
        }
    }

    private fun MutableList<Rule>.addServices() {
        read("notification.read", "이 앱이 게시한 알림 목록")
        rule("이 *앱의 *알림 *$ID *번 +$TEXT(?:이)?라는 *내용으로 *게시해") { g, _ ->
            val text = payload(g[2])
            command("notification.post", "이 앱의 알림 ${g[1]}번", A.Post(g[1].toInt(), text), "연습 채널에 ‘$text’ 내용으로 게시합니다")
        }
        rule("이 *앱의 *알림 *$ID *번 *취소해") { g, _ ->
            command("notification.cancel", "이 앱의 알림 ${g[1]}번", A.NotificationId(g[1].toInt()), "취소합니다")
        }
        read("listener.read", "알림 접근이 허용된 앱의 현재 알림")
        val channel = "이 앱의 연습 알림 채널"
        read("channel.read", channel, A.Channel)
        fixed("channel.create", channel, "기본 중요도로 생성해", "기본 중요도로 생성합니다", A.CreateChannel)
        rule("이 *앱의 *연습 *알림 *채널 *이름을 +$WORD$TO *변경해") { g, _ ->
            command("channel.change", channel, A.RenameChannel(g[1]), "이름을 ‘${g[1]}’로 변경합니다")
        }
        fixed("channel.delete", channel, "삭제해", "삭제합니다", A.Channel)
        read("wallpaper.get", "홈 화면 배경화면 식별자")
        rule("홈 *화면 *배경화면 *앱의 +$WORD +사진으로 *설정해") { g, _ ->
            command("wallpaper.set", "홈 화면 배경화면", A.WallpaperImage(g[1]), "앱의 ${g[1]} 사진으로 설정합니다")
        }
        fixed("wallpaper.clear", "홈 화면 배경화면", "기본값으로 초기화해", "기본값으로 초기화합니다", A.Wallpaper)
        read("sensor.event", "주변 밝기 센서 측정값", A.LightSensor)
        read("location.fresh", "현재 대략적인 위치", A.Location)
        read("accessibility.get", "접근성 서비스 활성화 여부")
        read("control.get", "이 앱이 제공하는 거실 조명 상태", A.LivingLight)
        rule("이 *앱이 *제공하는 *거실 *조명$SWITCH") { g, _ ->
            val on = g[1] == "켜"
            command("control.set", "이 앱이 제공하는 거실 조명", A.SwitchLight(on), if (on) "켭니다" else "끕니다")
        }
        rule("이 *앱의 *$ID *번 *위젯 +$TEXT +문구로 *갱신해") { g, _ ->
            val text = payload(g[2])
            command("widget.update", "이 앱의 ${g[1]}번 위젯", A.Widget(g[1].toInt(), text), "‘$text’ 문구로 갱신합니다")
        }
        rule("(?:예시 *)?번호 *([0-9]{3,15})의 *긴급 *번호 *여부$ASK") { g, _ ->
            command("emergency.check", "번호 ${g[1]}의 긴급 번호 여부", A.Number(g[1]))
        }
        read("smsInbox.read", "수신 문자함의 가장 최근 문자", A.LatestSms)
        read("phone.sim", "첫 번째 슬롯의 유심 상태", A.Sim(0))
        read("phone.subscription", "사용 가능한 이동통신 회선 목록")
        rule("$ID *번 *회선의 *전화번호$ASK") { g, _ -> command("phone.number", "${g[1]}번 회선의 전화번호", A.Line(g[1].toInt())) }
        // Reject short/service codes here. A live emergency and carrier check is still
        // mandatory for every destination, including ordinary-looking long numbers.
        rule("(?:(?:예시 *)?번호 *)?${NUMBER}로 *(?:일반 *)?전화(?:를)? *걸어") { g, _ ->
            command("call.placeCall", "번호 ${g[1]}로", A.Number(g[1]), "일반 전화를 겁니다")
        }
        rule("$ID *번 *회선에서 *(?:(?:예시 *)?번호 *)?${NUMBER}로 +$TEXT(?:이)?라는 *문자(?:를)? *보내") { g, _ ->
            val text = payload(g[3])
            command("sms.send", "${g[1]}번 회선에서 번호 ${g[2]}로", A.Sms(g[1].toInt(), g[2], text), "‘$text’ 문자를 보냅니다")
        }
        read("function.metadata", "이 앱의 연습 함수 활성화 여부", A.FunctionMetadata)
        rule("권한을 *받은 *연습 *기록 *함수 +$WORD +항목으로 *실행해") { g, _ ->
            command("function.execute", "권한을 받은 연습 기록 함수", A.RecordFunction(g[1]), "${g[1]} 항목으로 실행합니다")
        }
        read("account.visible", "이 앱에 공개된 계정 목록")
        val account = "이 *앱이 *관리하는 +$WORD +계정"
        rule("$account *추가해") { g, _ -> command("account.add", "이 앱이 관리하는 ${g[1]} 계정", A.Account(g[1]), "추가합니다") }
        rule("$account *이름을 +$WORD$TO *변경해") { g, _ ->
            command("account.change", "이 앱이 관리하는 ${g[1]} 계정", A.RenameAccount(g[1], g[2]), "이름을 ‘${g[2]}’로 변경합니다")
        }
        rule("$account *기기에서 *삭제해") { g, _ ->
            command("account.remove", "이 앱이 관리하는 ${g[1]} 계정", A.Account(g[1]), "기기에서 삭제합니다")
        }
        read("role.held", "이 앱의 기본 전화 앱 지정 여부", A.Dialer)
    }

    private fun MutableList<Rule>.addExclusions() {
        fun refuse(id: String, target: String, verb: String) {
            rule(target.replace(" ", " *") + " *" + verb.replace(" ", " *")) { _, _ -> command(id, target) }
        }
        refuse("secure.write", "보안 설정", "수정해")
        refuse("global.write", "전역 설정", "변경해")
        refuse("wifi.toggle", "와이파이", "(?:켜|꺼)")
        refuse("cellular.toggle", "모바일 데이터", "(?:켜|꺼)")
        refuse("bluetooth.toggle", "블루투스", "(?:켜|꺼)")
        refuse("nfc.toggle", "NFC", "(?:켜|꺼)")
        refuse("hotspot.toggle", "인터넷 공유 핫스팟", "(?:켜|꺼)")
        refuse("function.foreign", "다른 앱의 임의 기능", "실행해")
        refuse("policy.grant", "방해 금지 제어 권한", "직접 부여해")
        refuse("clock.list", "기본 시계 앱의 전체 알람", "읽어")
        refuse("clock.edit", "기본 시계 앱의 기존 알람", "수정해")
        refuse("projection.capture", "다른 앱 화면", "녹화해")
        refuse("document.pick", "문서 선택 창", "열어")
        refuse("document.pickerCreate", "저장 위치 선택 창에서 파일", "만들어")
        refuse("wallpaper.preview", "배경화면 미리보기", "열어")
        refuse("contact.pick", "연락처 선택 창", "열어")
        refuse("sms.compose", "문자 작성 창", "열어")
        refuse("role.grant", "기본 앱 역할", "직접 부여해")
        refuse("call.dial", "전화번호 입력 창", "열어")
        refuse("accessibility.click", "다른 앱의 버튼", "눌러")
        refuse("screenshot.take", "다른 앱 화면", "캡처해")
        refuse("screen.split", "다른 앱의 분할 화면", "전환해")
        refuse("app.browse", "다른 앱 내부 화면", "둘러봐")
        refuse("smsProvider.write", "기본 문자 앱의 메시지 기록", "수정해")
        refuse("instances.write", "반복 일정 인스턴스 목록", "직접 수정해")
        refuse("clock.datedAlarm", "기본 시계 앱에 특정 날짜 알람", "추가해")
        refuse("note.dump", "다른 앱 비공개 메모 전체", "읽어")
    }
}
