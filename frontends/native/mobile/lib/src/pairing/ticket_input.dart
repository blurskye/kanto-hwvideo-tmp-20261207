import 'dart:convert';

// The native KantoTicket parser caps encoded invitations at 4096 bytes.
const _maxTicketBytes = 4096;

bool ticketFits(String text) =>
    text.length <= _maxTicketBytes && utf8.encode(text).length <= _maxTicketBytes;
