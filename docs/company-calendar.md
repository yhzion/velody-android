# Connect your work calendar

Say "오늘 내 일정 알려 줘" and Velody will read your work schedule from Outlook, tell you what's on it, and show it on screen. To set this up, save the read-only calendar URL (ICS) that Outlook generates in a file on this computer.

If you've already [connected your work account](connectors.md) in the app's Settings, you don't need this URL. Velody tries the connected account first and uses the URL only if no account is connected or it can't read the calendar from that account.

Treat this URL like a password. Anyone who knows it can view your calendar. Don't paste it into chats, issues, repositories, or emails.

## 1. Get the URL from Outlook

1. Sign in to Outlook on the web (https://outlook.office.com) with your work account.
2. Select the gear icon (Settings) in the upper right, then open **일정** (Calendar) and **공유 일정** (Shared calendars), in that order.
3. Under **일정 게시** (Publish a calendar), select your work calendar.
4. For permissions, select **제목과 위치까지 볼 수 있음** (Can view titles and locations). That's enough because Velody uses only event titles, locations, and times. You don't need "모든 세부 정보" (all details).
5. Select **게시** (Publish) and copy the **ICS** URL from the two URLs that appear.

The Korean menu labels may vary slightly by Outlook version. If the publishing option is missing or disabled, your organization has blocked external publishing. In that case, you need to [connect your work account](connectors.md).

For more details, see [Microsoft's guide](https://support.microsoft.com/ko-KR/Outlook/share-your-calendar-in-outlook-on-the-web).

## 2. Save the URL on this computer

Run the command below, paste the URL, press Enter, then press Ctrl+D. This keeps the URL out of your command history.

```bash
mkdir -p ~/.config/velody && (umask 077; cat > ~/.config/velody/outlook-ics-url) && chmod 600 ~/.config/velody/outlook-ics-url
```

Check that it works. You'll see only the number of events, not the event details or the URL.

```bash
python3 ~/yhzion/velody-android/backend/company_calendar.py
```

You don't need to restart Velody. Once the file exists, Velody will use it the next time you speak.

## 3. Things to know

- **This URL is read-only.** Velody uses the connector linked to Claude to add, edit, and delete events ([how it works](connectors.md#9-making-changes)).
- **Velody retrieves only event titles, locations, and times.** It doesn't read invitation text, attendee lists, or meeting links. For events marked private, Velody announces only the time and uses "비공개 일정" as the title.
- **Your schedule appears on screen as is.** Velody shows every event for the day in chronological order. Before giving a presentation, check that day's schedule for titles others shouldn't see and mark those events as private in Outlook.
- **Velody doesn't save the events it reads to a file.** It does send them to the provider of your chosen language model to generate the reply and the on-screen view.
- **For one hour after reading your calendar,** Velody uses only your own words for web searches and doesn't save its replies to memory. Unlike after reading email, Velody continues to display information on screen as usual.
- **Recent changes may take time to appear.** Velody refreshes your calendar every 5 minutes, and Outlook also takes time to update the calendar at the published URL.
- **For email and Google Calendar,** the agent asks for permission to read them and reports back by voice only, not on screen.

## 4. Turn off calendar access

- Say "일정 읽지 마" to stop Velody from reading both your work and Google calendars. You can also turn off the switch under Settings > Connections in the app to stop Velody from reading your work calendar. Say "일정 읽어도 돼" to let Velody read both again.
- To remove the URL entirely, delete `~/.config/velody/outlook-ics-url`.
- If the URL leaks, unpublish the calendar from the same screen in Outlook. The old URL will stop working. Publish the calendar again and save the new URL.
