# Connect your email and calendar

In the app, go to Settings > **Connections** to let Velody read email and calendar events from your Microsoft 365 work account. Once connected, Velody checks your work account when you ask "오늘 내 일정 알려 줘" or "새 메일 왔어?".

In addition to reading email and calendar events, Velody can add, edit, and delete events and send and move email. Admin approval and sign-in grant read access only. **You review and approve each change separately** ([section 9](#9-making-changes)). Velody makes changes only through the connector linked to Claude.

## 1. Two ways to connect

| Connection | What you need | Speed and cost |
|---|---|---|
| **Microsoft 365** (direct sign-in) | Your organization's admin approves once, and you sign in once | Fast and free |
| **Microsoft 365, via Claude** | Microsoft 365 connected to your Claude account and Claude signed in on this computer | Each read takes 4–10 seconds and uses a small amount of your Claude allowance |

When both connections are available, Velody reads directly and doesn't ask Claude. If your direct sign-in expires, Velody switches to Claude. It chooses a connection separately for email and calendar. If your admin approved only calendar access, Velody reads your calendar directly and your email through Claude.

Each switch appears on the card for the connection Velody currently uses to read that data.

## 2. Sign in directly

1. In the app, select the gear icon to open Settings. Under **Connections**, select **Connect** on the "Microsoft 365" card.
2. The Microsoft sign-in page opens in your browser. Sign in with your work account. You enter your password only on Microsoft's page. Velody never receives it.
3. Once you sign in, you return to the app. The card shows your account and "Active".

Signing in lets Velody read your work email and calendar. Use the switches on the card to turn off anything you don't want Velody to read. Anything you've previously told Velody not to read stays off even after you sign in.

### If you see the "승인 필요" (Approval required) screen

Your organization's admin hasn't approved this app yet. Do one of the following:

- On that screen, enter a reason and submit an approval request.
- Return to the app and select **Send approval link** on the card to send your admin a link.

Once your admin approves the request, select **Connect** on the card again. If you're already signed in and were waiting for approval for just email or just the calendar, you don't need to sign in again. Select **Check approval** on the card or reopen Settings to enable access.

## 3. What your admin approves

Your admin opens the link with your organization's admin account and selects **Accept** (수락) once. Approval is complete even if a message then says the page can't be opened.

| Permission | What it allows |
|---|---|
| Mail.Read | Read the signed-in user's own email |
| Calendars.Read | Read the signed-in user's own calendar |
| openid, profile, offline_access | Identify the signed-in user and keep them signed in |

These are all **delegated permissions**. The app can't read anything on its own. It reads on behalf of the signed-in user and can read only what that user can see. Admin approval doesn't grant access to other employees' mailboxes. You're the only person who signs in to Velody.

To restrict access further, your admin can open this app under **Enterprise applications** in the Microsoft Entra admin center, set **Assignment required?** to "Yes" under Properties, and assign only you as a user. Other employees then can't sign in to this app.

## 4. Register the app with your organization (once)

Direct sign-in requires an app registered in your organization's directory. Create it under **App registrations** at [entra.microsoft.com](https://entra.microsoft.com).

| Field | Value |
|---|---|
| Name | Velody |
| Supported account types | Accounts in this organizational directory only (single tenant) |
| Authentication, Add a platform | Android |
| Package name | `io.github.yhzion.velody` |
| Signature hash | `kV2GU8xT7ZPyjzpLzuv8/+9mDoA=` |
| Generated redirect URI | `msauth://io.github.yhzion.velody/kV2GU8xT7ZPyjzpLzuv8%2F%2B9mDoA%3D` |
| API permissions | Microsoft Graph, delegated permissions: `Mail.Read`, `Calendars.Read` |

Don't create a client secret. The mobile app is a public client and signs in without one.

Save the IDs for the app you registered in `~/.config/velody/microsoft.json` on this computer. Both values are on the app's Overview page. This repository is public, so don't put the IDs here.

```json
{"client_id": "Application (client) ID", "tenant": "Directory (tenant) ID"}
```

You don't need to restart Velody. If the file is missing, the card shows "Not set up".

## 5. Read email and calendar events through Claude

If the Microsoft 365 connector is linked to your Claude account and Claude Code on this computer is signed in to that account, there's nothing else to set up. Velody finds and uses the connector automatically.

The connector can also send and delete email. For each request, Velody allows just one tool and blocks all others. Claude can call that tool only once, with exactly the input Velody prepared, so it can't change the content or send anything twice. Velody ends the session as soon as the tool responds, so Claude has no opportunity to read an email and act on its contents. Velody doesn't keep a conversation history either.

To check that it works, run the command below. It shows only the number of events and uses a small amount of your Claude allowance.

```bash
python3 ~/yhzion/velody-android/backend/company_read.py
```

## 6. Turn off access or disconnect

- **Turn off access temporarily**: Turn off the switch on the card or say "메일 읽지 마" or "일정 읽지 마". Voice commands also turn off access to the corresponding Google service. The switches affect only your work account.
- **Sign out**: Select **Disconnect** on the card to remove your sign-in information from this computer. Your organization's approval stays in place, so you won't need to request it again when you reconnect. If the Claude connection is still available, Velody will keep reading through Claude. To stop Velody from reading entirely, turn off the switches too.
- **Revoke approval**: Your admin deletes the app or revokes its permissions under **Enterprise applications** in the Entra admin center.
- **Disconnect from Claude**: Disconnect Microsoft 365 in the connector settings at claude.ai.

## 7. Things to know

- **Velody sends what it reads to the language model provider.** To generate a reply, Velody sends the data to the provider of the model you selected in the app. When Velody reads through Claude, the data also passes through Anthropic.
- **For calendar events, Velody uses only titles, locations, and times.** It doesn't read invitation text, attendee lists, or meeting links aloud or show them on screen. For events marked private, it announces only the time.
- **Velody reports email by voice only.** It doesn't save email to memory or disk. Only when you review a proposed change does Velody briefly show the recipient, sender, subject, and outgoing message body on screen. For attachments, it reads only the file names.
- **Velody doesn't speak when other people are present.**
- **Your sign-in information is stored only in `~/.config/velody/microsoft-token.json` on this computer.** Other users can't read it, and it isn't stored on your phone or in logs.
- **Velody keeps calendar events in memory briefly.** It refreshes them after 1 minute with direct sign-in or 10 minutes with Claude. With Claude, a recent change may take an extra refresh to appear.
- **After 90 days of inactivity,** you're signed out. You're also signed out if you change your password or your organization revokes your session.

## 8. Card status messages

| Status | What it means and what to do |
|---|---|
| Not set up | The IDs for your organization's app are still missing. See section 4 |
| Not connected | You haven't signed in before, or Microsoft 365 isn't connected to Claude |
| Approval required, Partially active | Wait for your admin's approval |
| Active | Velody is currently reading through this connection |
| On standby | Velody is reading directly, so it isn't using Claude |
| Signed out | Sign in again. For the Claude connection, sign in to Claude on this computer |
| Usage limit reached | Wait for your Claude allowance to reset. The card shows the reset time |
| Unreachable | Try reading again in a little while |

If Velody can't read your calendar, it explains why instead of saying "일정이 없다".

## 9. Making changes

Choosing an email to send or an event to change doesn't send the email or change the event right away. For example, when you send a file through Gmail, even after you choose a contract in response to ‘어느 계약서를 보낼까요?’, you still review the recipient and contents and separately approve **‘메일 보내기’**. For calendar events, review the account, time, and proposed changes.

To approve, press the corresponding button. If the prompt shows **“벨로디, 승인”**, you can also say that phrase once the prompt has been on screen for 1 second. This has the same effect as pressing the first button indicated. Saying just “네” or “승인” doesn't send anything or make a change. Use the button if audio from a song or video overlaps your voice, if Velody thinks a guest is present, or if you hear an echo of something Velody read aloud. [Approval applies only to the one question currently on screen](cuestream-contract.md#questions-and-approvals).

If you decline or the prompt closes without your approval, Velody doesn't carry out the proposed action. If the connection drops and comes back in time for the prompt to reappear, review the details shown again.

| What you say | What Velody does | Account |
|---|---|---|
| "내일 3시에 치과 일정 넣어 줘" | Adds one event. If you already have an event at that time, the card flags the conflict | Work, Google |
| "그 회의 4시로 옮겨 줘" | Edits the title, time, or location. Velody edits only events you created | Work, Google |
| "내일 치과 일정 지워 줘" | Deletes the event. If it has attendees, the card tells you they'll receive a cancellation notice | Work, Google |
| "김 대리에게 메일 보내 줘" | Sends an email. File attachments are available only in Gmail | Work, Gmail |
| "광고 메일 지워 줘" | Moves the email to Trash without deleting it permanently | Work, Gmail |
| "그 메일 보관해 줘" | Moves the email to Archive | Work, Gmail |
| "스팸으로 옮겨 줘" | Moves the email to Spam | **Gmail only** |

- If you say "지메일", "구글", or "개인", Velody uses your Google account. Otherwise, it uses your work account. The card shows which account Velody will use.
- **Velody can't move work email to Spam.** The Microsoft 365 connector doesn't allow it. Mark the email as junk yourself in Outlook.
- Velody doesn't add attendees to events.
- **If the connector doesn't respond after you approve an action**, that's different from not approving it. Velody can't tell whether the email was sent or the change was made, so it asks you to check for yourself instead of claiming success or sending it again. If the connector reports a failure, Velody tells you and asks you to check for yourself.

## 10. Google accounts

Velody reads and makes changes in Gmail and Google Calendar through the **Gmail** and **Google Calendar** connectors linked to your Claude account. You need to connect them in the connector settings at claude.ai and sign in to that account in Claude Code on this computer. If a connector is disconnected, Velody says "다시 연결해야 한다".

The first time you ask Velody to read from your Google account, it asks for permission once. Saying "메일 읽지 마" or "일정 읽지 마" turns off access to the corresponding service for both your Google and work accounts.
