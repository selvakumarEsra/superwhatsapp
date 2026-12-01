---
id: ZCAL-DOC
title: Google Calendar invites from chats
owner: selvakumarEsra
priority: high
---

<!-- id: ZCAL-DOC -->
# Google Calendar invites from chats

SuperWhatsapp connects to the person's Google Calendar. An appointment or plan that comes up in a chat becomes a Google Calendar event, and the people involved are invited by email.

- **Connecting.** The person creates their own "Desktop app" OAuth client in Google Cloud. They paste its client ID and secret into Settings › Znga › Google Calendar, then click Connect, which signs in to Google in the browser. SuperWhatsapp never sees the Google password. The sign-in it receives is kept in the system keychain, and only the calendar-events permission is asked for.
- **Finding appointments.**
  - Znga notices incoming messages that look like an appointment, with a day and a time, in chats it may read, and offers an invite.
  - Any message's menu offers **Add to Google Calendar**.
  - Plans from "Find plans" (REQ-ZNGA-022) offer the same.
- **The invite card.** A card in the Znga chat shows the title, start and end, place and guests. Every field can be changed before sending.
- **Guests and emails.** Guests come from the chat. WhatsApp contacts carry no email address, so each guest's email comes from Znga's address book or from an address that person wrote in the chat. Otherwise the card asks the person to type it. Addresses the person confirms are remembered for next time.
- **Sending.** Nothing is created and no one is invited until the person clicks **Send invites**. Google then emails the invitations.

The house rules of specs/znga.md and specs/znga-chat.md still apply:
- Znga is opt-in.
- Znga never reads locked or excluded chats.
- Every request passes the Sentinel and is logged without message text.
- Fork code stays in `src/znga/`. No upstream file changes: the message menu item uses the existing Znga menu hook.

The .ics file of REQ-ZNGA-022 stays as the way to add a plan when Google Calendar is not connected.

<!-- id: REQ-ZCAL-001 -->
## SuperWhatsapp MUST connect to Google Calendar with the person's own OAuth client

Settings › Znga › Google Calendar takes an OAuth client ID and secret and offers **Connect**. Connect opens Google's sign-in in the browser. It uses PKCE and a one-time redirect to 127.0.0.1, and asks only for calendar events and the account's email address. When it is connected, Settings shows the Google account's email address and offers **Disconnect**. The settings also explain how to create the client.

implementations:
  - src/znga/gcal.rs:auth_url
  - src/znga/gcal.rs:connect
  - src/znga/gcal.rs:redirect_code
  - src/znga/gcal.rs:access_token
  - src/znga/keys.rs:store_secret
  - src/znga/ui.rs:google_calendar

verifies:
  - src/znga/gcal.rs:the_sign_in_link_asks_for_calendar_events_with_pkce
  - src/znga/gcal.rs:only_the_redirect_with_our_state_is_taken
  - src/znga/gcal.rs:the_refresh_token_lives_in_the_keychain_and_disconnect_forgets_it
  - src/znga/gcal.rs:the_email_comes_from_the_id_token

## Acceptance
<!-- id: REQ-ZCAL-001.A1 -->
- The sign-in link asks for the `calendar.events`, `openid` and `email` scopes, with a PKCE S256 challenge, a random state and a 127.0.0.1 redirect.
<!-- id: REQ-ZCAL-001.A2 -->
- A redirect whose state differs from the one sent is refused.
<!-- id: REQ-ZCAL-001.A3 -->
- The refresh token and client secret are kept in the system keychain, never in a file. Disconnect deletes them.
<!-- id: REQ-ZCAL-001.A4 -->
- An expired access token is renewed with the refresh token. A refused renewal shows that the account must be connected again.

<!-- id: REQ-ZCAL-002 -->
## Appointments in chats MUST become invite cards in the Znga chat

An invite card comes from three places:
- **On its own.** An incoming text message in a visible, unmuted chat that names a day and a time is read, with the few messages before it. This happens at most once per chat every 10 minutes.
- **From the menu.** A message's menu item **Add to Google Calendar** does the same for that message.
- **From a plan.** A plan card's **Add to calendar**.

When the engine finds an appointment, the Znga chat shows an invite card. When it finds none, a menu request says so; an automatic one stays silent.

implementations:
  - src/znga/invite.rs:looks_like_appointment
  - src/znga/hooks.rs:request_appointment
  - src/znga/chat.rs:appointment_answered
  - src/znga/chat_ui.rs:message_menu
  - src/znga/sentinel.rs:Action.FindPlan

verifies:
  - src/znga/invite.rs:appointments_are_told_apart_from_chatter
  - src/znga/chat.rs:an_appointment_in_a_chat_becomes_an_invite_for_the_contact
  - src/znga/chat.rs:a_missing_email_is_asked_for_and_locked_chats_are_never_read

## Acceptance
<!-- id: REQ-ZCAL-002.A1 -->
- "Can we meet tomorrow at 5pm?" and "Dentist on Friday 10:30" look like appointments. "ok see you" and "I'm 5 minutes away" do not.
<!-- id: REQ-ZCAL-002.A2 -->
- A chat that is muted, locked or excluded never starts a request on its own. Locked and excluded chats never do.
<!-- id: REQ-ZCAL-002.A3 -->
- Automatic reading can be turned off in Settings with "Offer calendar invites for plans in chats".
<!-- id: REQ-ZCAL-002.A4 -->
- The menu item appears on text messages in chats Znga may read, and opens the Znga chat, where the card arrives.

<!-- id: REQ-ZCAL-003 -->
## The invite MUST invite the people from the chat, asking for emails Znga does not have

The guests start as:
- the other person, for a direct chat;
- the sender and anyone @mentioned, for a group, unless they are the person themselves.

Each guest's email comes from the first place that has one:
1. Znga's address book;
2. an address that person wrote in the chat, marked "found in chat";
3. otherwise an empty field reading "Ada's email".

The person can untick a guest, type or correct an email, add a group member, or add any email. Send invites stays disabled while a ticked guest has no valid email.

implementations:
  - src/znga/invite.rs:Invite
  - src/znga/invite.rs:guests_for
  - src/znga/invite.rs:email_in
  - src/znga/invite.rs:Book
  - src/znga/chat.rs:invite_item
  - src/znga/chat_ui.rs:invite_card

verifies:
  - src/znga/invite.rs:emails_are_found_and_checked
  - src/znga/invite.rs:the_book_comes_first_then_the_chat
  - src/znga/invite.rs:guests_come_from_the_chat_and_never_include_me
  - src/znga/invite.rs:an_invite_waits_for_every_ticked_guests_email
  - src/znga/chat.rs:a_missing_email_is_asked_for_and_locked_chats_are_never_read

## Acceptance
<!-- id: REQ-ZCAL-003.A1 -->
- A direct chat's invite lists that contact. A group's invite lists the sender and the people mentioned, never the person themselves.
<!-- id: REQ-ZCAL-003.A2 -->
- A saved email is used first. Otherwise the address in that contact's own messages is used, marked as found in chat.
<!-- id: REQ-ZCAL-003.A3 -->
- A ticked guest without a valid email keeps Send invites disabled, and the card asks for that email by name.
<!-- id: REQ-ZCAL-003.A4 -->
- Emails used in a sent invite are remembered in Znga's address book for those contacts.

<!-- id: REQ-ZCAL-004 -->
## Send invites MUST create the event in Google Calendar and have Google email the guests

Send invites creates the event in the primary calendar with:
- the title, start, end, place and notes;
- the time zone of this computer;
- the ticked guests as attendees.

Google is asked to email them the invitation. The card then shows "Invited N people" with a link that opens the event. If Google is not connected, the card offers Connect and the .ics file instead.

implementations:
  - src/znga/gcal.rs:event_body
  - src/znga/gcal.rs:insert_event
  - src/znga/hooks.rs:send_invite
  - src/znga/sentinel.rs:Action.Invite
  - src/znga/hooks.rs:drive_invites

verifies:
  - src/znga/gcal.rs:the_event_invites_the_guests_in_this_time_zone
  - src/znga/sentinel.rs:only_the_person_sends_invites_and_plans_are_never_read_in_hidden_chats
  - src/znga/chat.rs:an_appointment_in_a_chat_becomes_an_invite_for_the_contact

## Acceptance
<!-- id: REQ-ZCAL-004.A1 -->
- The event request carries the title, RFC 3339 start and end with the IANA time zone, the location, the description, and one attendee per ticked guest. The request URL has `sendUpdates=all`.
<!-- id: REQ-ZCAL-004.A2 -->
- Only the person's click sends invites. The Sentinel refuses an invite that does not come from the person.
<!-- id: REQ-ZCAL-004.A3 -->
- A failure from Google shows its reason on the card, and Send invites can be clicked again.
<!-- id: REQ-ZCAL-004.A4 -->
- The Sentinel log records the invite with the number of guests, without the title or the emails.
