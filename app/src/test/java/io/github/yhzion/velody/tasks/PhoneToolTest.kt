package io.github.yhzion.velody.tasks

import io.github.yhzion.velody.tasks.PhoneTool.Mode.*
import io.github.yhzion.velody.tasks.ToolAvailability.*
import java.time.ZonedDateTime
import org.junit.Assert.*
import org.junit.Test

class PhoneToolTest {
    private val now = ZonedDateTime.parse("2027-01-01T08:00:00Z")

    @Test fun allSettledRequestsHaveOneLocalDispositionAndRejectSecondClauses() {
        val seen = mutableSetOf<String>()
        for (line in phoneToolRequests.lines()) {
            val (mode, id, request) = line.split(' ', limit = 3)
            assertTrue(id, seen.add(id))
            val command = requireNotNull(PhoneCommandParser.parse(request, now)) { request }
            val tool = command.tool
            assertSame(request, PhoneToolCatalog[id], tool)
            assertEquals(request, mode, tool.mode.name)
            assertTrue(id, tool.api.isNotBlank() && tool.evidence.isNotBlank())
            if (tool.mode == W) {
                val proposal = requireNotNull(command.proposal) { id }
                assertTrue(id, proposal.contains(command.target) && proposal.endsWith("진행할까요?"))
            } else assertNull(id, command.proposal)
            if (tool.mode == X) {
                assertNull(id, tool.executor)
                assertTrue(id, Regex("[가-힣]").containsMatchIn(tool.reason.orEmpty()))
            } else {
                assertNull(id, tool.reason)
                assertNotNull(id, tool.executor)
            }
            assertNull(id, PhoneCommandParser.parse("$request 그리고 전화 걸어 줘", now))
            assertNull(id, PhoneCommandParser.parse("손전등 켜고 $request", now))
            if (tool.mode != PhoneTool.Mode.R) {
                assertTrue(id, PhoneCommandParser.reserved("$request 하지 마"))
            }
        }
        assertEquals(145, seen.size)
        assertEquals(seen, PhoneToolCatalog.all.map { it.id }.toSet())
        assertEquals(mapOf(R to 51, W to 67, X to 27), PhoneToolCatalog.all.groupingBy { it.mode }.eachCount())
    }

    @Test fun missingGatesAreIndependentAndExclusionsAreNeverAvailable() {
        for (tool in PhoneToolCatalog.all) for (sdk in 30..37) {
            val expected = when {
                tool.mode == X -> EXCLUDED
                sdk < tool.sdk -> SDK
                else -> AVAILABLE
            }
            val label = "${tool.id} SDK $sdk"
            assertEquals(label, expected, tool.availability(sdk, { true }, { true }, { true }))
            if (expected != AVAILABLE) continue
            if (tool.hardware != null) assertEquals(label, HARDWARE, tool.availability(sdk, { true }, { true }, { false }))
            if (tool.requiredGrant(sdk) != null) assertEquals(label, GRANT, tool.availability(sdk, { false }, { true }, { true }))
        }
    }

    @Test fun exactSchedulingBluetoothAndNotificationGrantsRespectPlatformBoundaries() {
        fun tool(id: String) = requireNotNull(PhoneToolCatalog[id])
        for (id in listOf("alarm.create", "alarm.change", "timer.create", "timer.change")) {
            assertNull(tool(id).requiredGrant(30))
            assertEquals(PhoneTool.Grant.EXACT_ALARMS, tool(id).requiredGrant(31))
        }
        assertEquals(PhoneTool.Grant.BLUETOOTH, tool("bluetooth.bonds").requiredGrant(30))
        assertEquals(PhoneTool.Grant.BLUETOOTH_CONNECT, tool("bluetooth.bonds").requiredGrant(31))
        assertNull(tool("notification.post").requiredGrant(32))
        assertEquals(PhoneTool.Grant.POST_NOTIFICATIONS, tool("notification.post").requiredGrant(33))
        assertEquals(PhoneTool.Grant.READ_WRITE_CONTACTS, tool("contact.delete").requiredGrant(37))
        assertEquals(PhoneTool.Grant.RESTRICTED_SEND_SMS, tool("sms.send").requiredGrant(37))
        assertEquals(PhoneTool.Hardware.MESSAGING, tool("sms.send").hardware)
        assertEquals(PhoneTool.Hardware.REAR_FLASH, tool("torch.set").hardware)
        assertEquals(33, tool("phone.number").sdk)
        assertEquals(34, tool("health.read").sdk)
        assertEquals(36, tool("function.execute").sdk)
        assertNull(PhoneToolCatalog["android.content.Intent"])
    }

    @Test fun relativeDaysAreDatesOnlyInTheCalendarRangeRule() {
        for ((offset, day) in listOf("오늘", "내일").withIndex()) {
            val range = requireNotNull(PhoneCommandParser.parse("$day 하루 동안의 일정 목록 알려 줘", now))
            val start = now.toLocalDate().plusDays(offset.toLong()).atStartOfDay(now.zone)
            assertEquals(PhoneArgs.CalendarRange(start, start.plusDays(1)), range.args)
            assertNull(PhoneCommandParser.parse("주소록의 $day 연락처 삭제해 줘", now))
        }
        assertNull(PhoneCommandParser.parse("오늘 또는 내일 하루 동안의 일정 목록 알려 줘", now))
    }
}

internal val phoneToolRequests = """
        R system.get 화면 자동 꺼짐 시간 알려 줘
        W system.put 화면 자동 꺼짐 시간 60초로 설정해 줘
        R brightness.read 시스템 화면 밝기 알려 줘
        W brightness.write 시스템 화면 밝기 128로 설정해 줘
        R secure.get 접근성 사용 설정 알려 줘
        R global.get 비행기 모드 설정 알려 줘
        R network.active 현재 기본 네트워크 알려 줘
        R network.links 기본 네트워크 연결 속성 알려 줘
        R network.capabilities 기본 네트워크 전송 방식과 기능 알려 줘
        W network.request 이 앱의 와이파이 연결 요청 7번 30초 동안 등록해 줘
        W network.release 이 앱의 와이파이 연결 요청 7번 해제해 줘
        R wifi.state 와이파이 상태 알려 줘
        R bluetooth.state 블루투스 상태 알려 줘
        R bluetooth.bonds 페어링한 블루투스 기기 목록 알려 줘
        R nfc.enabled NFC 사용 여부 알려 줘
        R cellular.service 1번 회선의 이동통신 서비스 상태 알려 줘
        R volume.get 미디어 음량 알려 줘
        W volume.set 미디어 음량 5단계로 설정해 줘
        R mute.get 미디어 음소거 알려 줘
        W mute.set 미디어 음소거 설정해 줘
        R ringer.get 벨소리 모드 알려 줘
        W ringer.set 벨소리 모드 진동으로 설정해 줘
        R dnd.get 현재 방해 금지 필터 알려 줘
        W dnd.set 이 앱의 방해 금지 모드 우선순위 알림만 허용하도록 설정해 줘
        R torch.get 후면 손전등 상태 알려 줘
        W torch.set 후면 손전등 켜 줘
        W focus.obtain 이 앱의 안내 음성용 오디오 포커스 일시적으로 요청해 줘
        W focus.release 이 앱의 안내 음성용 오디오 포커스 반납해 줘
        R vibrator.state 진동 장치 지원 여부 알려 줘
        W vibrator.vibrate 휴대전화 진동 300밀리초 동안 울려 줘
        W vibrator.cancel 이 앱의 진동 중지해 줘
        R alarm.next 다음 알람 시각 알려 줘
        R alarm.list 이 앱의 기상 알람 목록 알려 줘
        W alarm.create 이 앱의 기상 알람 7번 2030년 5월 3일 한국 시각 오전 7시로 등록해 줘
        W alarm.change 이 앱의 기상 알람 7번 2030년 5월 3일 한국 시각 오전 8시로 변경해 줘
        W alarm.cancel 이 앱의 기상 알람 7번 취소해 줘
        R timer.list 이 앱의 요리 타이머 목록 알려 줘
        W timer.create 이 앱의 요리 타이머 7번 10분으로 등록해 줘
        W timer.change 이 앱의 요리 타이머 7번 15분으로 변경해 줘
        W timer.cancel 이 앱의 요리 타이머 7번 취소해 줘
        R display.list 이 앱에서 볼 수 있는 디스플레이 목록 알려 줘
        R window.metrics 현재 앱 창 크기 알려 줘
        R window.brightness 현재 앱 창 밝기 알려 줘
        W window.brightnessSet 현재 앱 창 밝기 50퍼센트로 설정해 줘
        W flags.set 현재 앱 창의 화면 켜짐 유지 설정해 줘
        W flags.clear 현재 앱 창의 화면 켜짐 유지 해제해 줘
        W wake.acquire 이 앱의 CPU 절전 방지 30초 동안 설정해 줘
        W wake.release 이 앱의 CPU 절전 방지 해제해 줘
        R media.sessions 접근 가능한 미디어 세션 목록 알려 줘
        R media.state 선택한 재생 세션 상태 알려 줘
        W media.play 선택한 미디어 세션 재생해 줘
        W media.pause 선택한 미디어 세션 일시 정지해 줘
        W media.skip 선택한 미디어 세션 다음 곡으로 옮겨 줘
        W media.seek 선택한 미디어 세션 30초 지점으로 옮겨 줘
        R file.read 앱 전용 파일 예시.txt 읽어 줘
        W file.create 앱 전용 파일 예시.txt 내용을 연습으로 저장해 줘
        W file.edit 앱 전용 파일 예시.txt 값을 연습으로 변경해 줘
        W file.delete 앱 전용 파일 예시.txt 삭제해 줘
        R mediaStore.read 이 앱이 만든 사진 예시.jpg 읽어 줘
        W mediaStore.create 이 앱이 만든 사진 예시.jpg 생성해 줘
        W mediaStore.edit 이 앱이 만든 사진 예시.jpg 이름을 연습.jpg로 변경해 줘
        W mediaStore.delete 이 앱이 만든 사진 예시.jpg 삭제해 줘
        R contact.read 주소록의 예시 연락처 읽어 줘
        W contact.create 주소록의 예시 연락처 생성해 줘
        W contact.edit 주소록의 예시 연락처 값을 연습으로 변경해 줘
        W contact.delete 주소록의 예시 연락처 삭제해 줘
        R event.read 개인 캘린더의 예시 일정 읽어 줘
        W event.create 개인 캘린더의 예시 일정 2030년 5월 3일 한국 시각 오전 9시부터 한 시간 동안 등록해 줘
        W event.edit 개인 캘린더의 예시 일정 값을 연습으로 변경해 줘
        W event.delete 개인 캘린더의 예시 일정 삭제해 줘
        R reminder.read 예시 일정의 알림 읽어 줘
        W reminder.create 예시 일정의 알림 15분 전으로 등록해 줘
        W reminder.edit 예시 일정의 알림 15분 전으로 변경해 줘
        W reminder.delete 예시 일정의 알림 삭제해 줘
        R document.read 접근을 허용한 폴더의 예시 문서 읽어 줘
        W document.create 접근을 허용한 폴더의 예시 문서 생성해 줘
        W document.edit 접근을 허용한 폴더의 예시 문서 값을 연습으로 변경해 줘
        W document.delete 접근을 허용한 폴더의 예시 문서 삭제해 줘
        R provider.read 허용된 자료 제공자의 예시 항목 읽어 줘
        W provider.create 허용된 자료 제공자의 예시 항목 생성해 줘
        W provider.edit 허용된 자료 제공자의 예시 항목 값을 연습으로 변경해 줘
        W provider.delete 허용된 자료 제공자의 예시 항목 삭제해 줘
        R health.read 이 앱의 예시 체중 기록 읽어 줘
        W health.create 이 앱의 예시 체중 기록 2026년 12월 31일 한국 시각 오전 8시 값으로 65킬로그램을 기록해 줘
        W health.edit 이 앱의 예시 체중 기록 65킬로그램으로 변경해 줘
        W health.delete 이 앱의 예시 체중 기록 삭제해 줘
        R notification.read 이 앱이 게시한 알림 목록 알려 줘
        W notification.post 이 앱의 알림 7번 연습이라는 내용으로 게시해 줘
        W notification.cancel 이 앱의 알림 7번 취소해 줘
        R listener.read 알림 접근이 허용된 앱의 현재 알림 읽어 줘
        R channel.read 이 앱의 연습 알림 채널 알려 줘
        W channel.create 이 앱의 연습 알림 채널 기본 중요도로 생성해 줘
        W channel.change 이 앱의 연습 알림 채널 이름을 학습으로 변경해 줘
        W channel.delete 이 앱의 연습 알림 채널 삭제해 줘
        R wallpaper.get 홈 화면 배경화면 식별자 알려 줘
        W wallpaper.set 홈 화면 배경화면 앱의 예시 사진으로 설정해 줘
        W wallpaper.clear 홈 화면 배경화면 기본값으로 초기화해 줘
        R sensor.event 주변 밝기 센서 측정값 알려 줘
        R location.fresh 현재 대략적인 위치 알려 줘
        R accessibility.get 접근성 서비스 활성화 여부 알려 줘
        R control.get 이 앱이 제공하는 거실 조명 상태 알려 줘
        W control.set 이 앱이 제공하는 거실 조명 켜 줘
        W widget.update 이 앱의 7번 위젯 연습 문구로 갱신해 줘
        R emergency.check 예시 번호 2025550142의 긴급 번호 여부 확인해 줘
        R smsInbox.read 수신 문자함의 가장 최근 문자 읽어 줘
        R phone.sim 첫 번째 슬롯의 유심 상태 알려 줘
        R phone.subscription 사용 가능한 이동통신 회선 목록 알려 줘
        R phone.number 1번 회선의 전화번호 알려 줘
        W call.placeCall 예시 번호 +12025550142로 일반 전화를 걸어 줘
        W sms.send 1번 회선에서 예시 번호 +12025550142로 연습이라는 문자를 보내 줘
        R instances.read 2030년 5월 3일 한국 시각 하루 동안의 일정 목록 알려 줘
        R function.metadata 이 앱의 연습 함수 활성화 여부 확인해 줘
        W function.execute 권한을 받은 연습 기록 함수 연습 항목으로 실행해 줘
        R account.visible 이 앱에 공개된 계정 목록 알려 줘
        W account.add 이 앱이 관리하는 예시 계정 추가해 줘
        W account.change 이 앱이 관리하는 예시 계정 이름을 연습으로 변경해 줘
        W account.remove 이 앱이 관리하는 예시 계정 기기에서 삭제해 줘
        R role.held 이 앱의 기본 전화 앱 지정 여부 확인해 줘
        X secure.write 보안 설정 수정해 줘
        X global.write 전역 설정 변경해 줘
        X wifi.toggle 와이파이 켜 줘
        X cellular.toggle 모바일 데이터 켜 줘
        X bluetooth.toggle 블루투스 켜 줘
        X nfc.toggle NFC 켜 줘
        X hotspot.toggle 인터넷 공유 핫스팟 켜 줘
        X function.foreign 다른 앱의 임의 기능 실행해 줘
        X policy.grant 방해 금지 제어 권한 직접 부여해 줘
        X clock.list 기본 시계 앱의 전체 알람 읽어 줘
        X clock.edit 기본 시계 앱의 기존 알람 수정해 줘
        X projection.capture 다른 앱 화면 녹화해 줘
        X document.pick 문서 선택 창 열어 줘
        X document.pickerCreate 저장 위치 선택 창에서 파일 만들어 줘
        X wallpaper.preview 배경화면 미리보기 열어 줘
        X contact.pick 연락처 선택 창 열어 줘
        X sms.compose 문자 작성 창 열어 줘
        X role.grant 기본 앱 역할 직접 부여해 줘
        X call.dial 전화번호 입력 창 열어 줘
        X accessibility.click 다른 앱의 버튼 눌러 줘
        X screenshot.take 다른 앱 화면 캡처해 줘
        X screen.split 다른 앱의 분할 화면 전환해 줘
        X app.browse 다른 앱 내부 화면 둘러봐 줘
        X smsProvider.write 기본 문자 앱의 메시지 기록 수정해 줘
        X instances.write 반복 일정 인스턴스 목록 직접 수정해 줘
        X clock.datedAlarm 기본 시계 앱에 특정 날짜 알람 추가해 줘
        X note.dump 다른 앱 비공개 메모 전체 읽어 줘
    """.trimIndent()
