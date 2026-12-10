// History Filler reply check. Add this as a second file in the same Apps Script
// project as sheet-connector.gs. It searches your Gmail for answers from the
// companies in your sheet and marks the Result column:
//   -  they said no
//   +  they want an interview, a call or a test
//   ?  they wrote something it can't judge, so read it
// A note on the cell names the email. It only searches and reads mail: it sends,
// deletes and changes nothing. Results you typed yourself are never replaced.
// Nothing here can be reached through the connector's web link.

var NOTE_START = 'History Filler: ';
var TIME_LIMIT_MS = 5 * 60 * 1000; // Apps Script stops a run at six minutes

function onOpen() {
  var menu = SpreadsheetApp.getUi().createMenu('History Filler')
    .addItem('Check email for replies', 'checkReplies')
    .addItem('Check every day', 'startDailyCheck')
    .addItem('Stop the daily check', 'stopDailyCheck');
  // Added by sheet-leads.gs, when that file is in the project too.
  if (typeof addLeadMenu === 'function') addLeadMenu(menu);
  menu.addToUi();
}

function startDailyCheck() {
  stopDailyCheck();
  ScriptApp.newTrigger('checkReplies').timeBased().everyDays(1).atHour(7).create();
  SpreadsheetApp.getActiveSpreadsheet().toast('Replies will be checked every morning.', 'History Filler');
}

function stopDailyCheck() {
  ScriptApp.getProjectTriggers().forEach(function (t) {
    if (t.getHandlerFunction() === 'checkReplies') ScriptApp.deleteTrigger(t);
  });
}

function checkReplies() {
  var started = Date.now();
  var book = SpreadsheetApp.getActiveSpreadsheet();
  var rows = [];
  book.getSheets().forEach(function (sheet) { rows = rows.concat(applicationRows(sheet)); });

  // Newest applications first, so a long sheet still gets the recent ones. A
  // run that hits the time limit carries on from there next time.
  rows.sort(function (a, b) { return b.applied - a.applied; });
  var props = PropertiesService.getDocumentProperties();
  var from = Number(props.getProperty('replyCheckFrom')) || 0;
  if (from >= rows.length) from = 0;

  var marked = 0;
  var i = from;
  for (; i < rows.length && Date.now() - started < TIME_LIMIT_MS; i++) {
    var row = rows[i];
    var sameCompany = rows.filter(function (r) { return plainName(r.company) === plainName(row.company); });
    var found = replyFor(row, sameCompany);
    if (!found || found.mark === row.result) continue;
    var cell = row.sheet.getRange(row.row, row.resultColumn);
    cell.setNumberFormat('@'); // keeps "+" and "-" from being read as a formula
    cell.setValue(found.mark);
    cell.setNote(NOTE_START + found.mark + ' from "' + found.subject + '" (' + found.date.toDateString() + ')');
    marked++;
  }
  props.setProperty('replyCheckFrom', String(i < rows.length ? i : 0));
  var more = i < rows.length ? ' Run it again for the rest.' : '';
  book.toast('Marked ' + marked + ' result' + (marked === 1 ? '' : 's') + '.' + more, 'History Filler');
}

// The rows this may mark: a company and a date, with Result empty or holding a
// mark this script wrote that hasn't been changed since.
function applicationRows(sheet) {
  if (sheet.getLastRow() < 2) return [];
  var values = sheet.getRange(1, 1, sheet.getLastRow(), sheet.getLastColumn()).getValues();
  var names = values[0].map(function (v) { return String(v).trim().toLowerCase(); });
  var position = names.indexOf('position');
  var company = names.indexOf('company');
  var date = names.indexOf('date applied');
  var result = names.indexOf('result');
  if (company < 0 || date < 0 || result < 0) return [];
  var notes = sheet.getRange(1, result + 1, values.length, 1).getNotes();
  var out = [];
  for (var r = 1; r < values.length; r++) {
    var current = String(values[r][result]).trim();
    var note = String(notes[r][0] || '');
    var ours = current !== '' && note.indexOf(NOTE_START + current + ' ') === 0;
    var applied = new Date(values[r][date]);
    if (!String(values[r][company]).trim() || !values[r][date] || isNaN(applied.getTime())) continue;
    if (current !== '' && !ours) continue;
    out.push({
      sheet: sheet, row: r + 1, resultColumn: result + 1, result: current, applied: applied,
      company: String(values[r][company]).trim(),
      position: position < 0 ? '' : String(values[r][position]).trim(),
    });
  }
  return out;
}

// "Acme (Labs, Staffco), Inc." is searched for as "Acme".
function plainName(company) {
  return String(company).replace(/\(.*?\)/g, ' ')
    .replace(/[,.]?\s+(inc|llc|ltd|limited|corp|corporation|gmbh|co)\.?\s*$/i, '')
    .replace(/["{}]/g, ' ').replace(/\s+/g, ' ').trim().toLowerCase();
}

// The latest clear answer from a company since the application, or a "?" when
// they wrote but it isn't clear, or null.
function replyFor(row, sameCompany) {
  var name = plainName(row.company);
  if (name.length < 2) return null;
  var after = new Date(row.applied.getFullYear(), row.applied.getMonth(), row.applied.getDate());
  var search = '"' + name + '" after:' + Utilities.formatDate(new Date(after.getTime() - 864e5), Session.getScriptTimeZone(), 'yyyy/MM/dd') + ' -from:me -in:chats';
  var me = String(Session.getEffectiveUser().getEmail()).toLowerCase();
  var word = new RegExp('(^|[^a-z0-9])' + name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&') + '([^a-z0-9]|$)');

  var messages = [];
  GmailApp.search(search, 0, 20).forEach(function (thread) {
    thread.getMessages().forEach(function (m) { messages.push(m); });
  });
  messages.sort(function (a, b) { return b.getDate() - a.getDate(); });

  var unclear = null;
  for (var i = 0; i < messages.length; i++) {
    var m = messages[i];
    var sender = String(m.getFrom()).toLowerCase();
    var subject = String(m.getSubject());
    if (m.getDate() < after || (me && sender.indexOf(me) >= 0)) continue;
    var body = withoutQuotes(String(m.getPlainBody()).slice(0, 6000));
    var all = (sender + '\n' + subject + '\n' + body).toLowerCase();
    // The company has to be named, in an email about applying: not a job alert.
    if (!word.test(all) || !/appl|candida|interview|position|\brole\b|recruit|hiring/.test(all)) continue;
    if (/job ?alert|jobs? (for you|you may)|new jobs|recommended jobs|newsletter/i.test(sender + ' ' + subject)) continue;
    var mark = judge(subject + '.\n' + body);
    if (!mark) continue;
    // Two applications to one company: an email that names the other job is
    // about that one, and one that names neither could be about either.
    if (sameCompany.length > 1) {
      var names = function (r) { return r.position && all.indexOf(r.position.toLowerCase()) >= 0; };
      if (!names(row)) {
        if (sameCompany.some(names)) continue;
        mark = '?';
      }
    }
    var found = { mark: mark, subject: subject.slice(0, 120), date: m.getDate() };
    if (mark !== '?') return found;
    unclear = unclear || found;
  }
  // A clear mark from before is not turned back into a question.
  return row.result ? null : unclear;
}

// Drops the earlier emails quoted under a reply.
function withoutQuotes(body) {
  return body.split(/\n\s*(On .{5,120}wrote:|-{3,} ?Original Message ?-{3,}|From: .+\nSent: )/)[0]
    .split('\n').filter(function (line) { return !/^\s*>/.test(line); }).join('\n');
}

var SAID_NO = [
  // "not moving forward", "not going to move forward", "not able to proceed"
  /(\bnot|n't) (to )?(be )?((going|planning|able|in a position) to (be )?)?(move|moving|proceed|proceeding|progress|progressing|advance|advancing|go|going) (forward|ahead|further|with)\b/,
  /\bunable to (move|proceed|progress|advance) (you(r application|r candidacy)? )?(forward|ahead|further|with)\b/,
  /(\bnot|n't) (to )?(move|proceed|progress|advance) (you(r application)? )?(forward|ahead|further|to the next|with your)\b/,
  /\b(move|moved|moving|proceed|proceeding|go|going) (forward |ahead )?with (an)?other (candidate|applicant)/,
  /\b(pursue|pursuing|selected|chosen|hired|offered the (position|role) to) (an)?other (candidate|applicant)/,
  /\b(you (were|have not been|were not)|not been|wasn't|weren't|not) selected\b/,
  /\b(position|role|job|requisition) (has been|was|is now) (filled|closed|cancel+ed|put on hold)\b/,
  /\bregret to (inform|tell|let you know|advise)\b/,
  /\bno longer (being )?(consider|accepting|hiring|moving)/,
  /\bwill not be (considering|offering|able to offer)\b/,
];
// "Unfortunately that time isn't open" is about the calendar, not the answer.
var SORRY_NO = /\bunfortunately\b.{0,160}(\b(not|unable|cannot)\b|n't\b)/;
var SCHEDULING = /\b(slot|calendar|available|availability|(that|this) (time|day|date) (is|isn't|was))\b/;
var WANTS_YOU = [
  /\b(schedule|set up|arrange|book) (a|an|your|some)? ?(\w+ ){0,3}(interview|call|chat|conversation|meeting|time|screen)\b/,
  /\b(invite|inviting|invited) you\b.{0,80}\b(interview|next (round|stage|step)|assessment|test|call|chat|meet)/,
  /\b(would|'d) (really )?(like|love) to (speak|chat|talk|meet|interview|schedule|connect|set up|learn more)\b/,
  /\b(phone|video|recruiter) (screen|interview)\b/,
  /\binterview (request|invitation|invite|confirmation|availability)\b/,
  /\b(your|share|send( us| me)?( your)?|what is your) availability\b/,
  /calendly\.com|\bpick a time\b/,
  /\b(complete|take|submit) (a|an|the|this|our) (\w+ ){0,3}(assessment|art test|skills test|coding (test|challenge)|take.home|test assignment)\b/,
  /\b(move|moving) (you )?(forward|ahead) (to|in|with your)\b.{0,40}\b(interview|next (round|stage|step)|process)/,
  /\b(pleased|excited|happy|delighted) to (offer|extend)\b/,
];
var ONLY_RECEIVED = /\b(thank(s| you)( (very|so) much)? for (applying|your (application|interest|submission))|(we('ve| have)? )?received your (application|resume)|application (has been )?(received|submitted|sent))\b/;

// '-', '+', '?' or '' (nothing to mark) for one email's words.
function judge(text) {
  var sentences = String(text).toLowerCase().replace(/[‘’]/g, "'")
    // Mail wraps lines mid-sentence; only a blank line ends one.
    .replace(/\r/g, '').replace(/\n\s*\n/g, '. ').replace(/\s+/g, ' ')
    .split(/[.!?]+\s/);
  var yes = false;
  for (var i = 0; i < sentences.length; i++) {
    var s = sentences[i];
    if (SAID_NO.some(function (re) { return re.test(s); }) || (SORRY_NO.test(s) && !SCHEDULING.test(s))) return '-';
    // "If your skills match, we'll schedule an interview" promises nothing.
    if (/\b(if|should (you|your|we)|whether|may|might)\b/.test(s) && !/\blet (me|us) know\b/.test(s)) continue;
    if (WANTS_YOU.some(function (re) { return re.test(s); })) yes = true;
  }
  if (yes) return '+';
  return ONLY_RECEIVED.test(sentences.join('. ')) ? '' : '?';
}
