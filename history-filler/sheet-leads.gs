// History Filler job leads. Add this as another file in the same Apps Script
// project as sheet-replies.gs. It reads job-alert emails you signed up for from
// recruiters and lists the jobs in a separate spreadsheet called "Job leads",
// which History Filler's Find jobs page can search. It only reads mail: it
// sends, deletes and changes nothing, and it never opens the links.
//
// The leads go in their own spreadsheet because Find jobs can only read one
// shared as "Anyone with the link can view". Your application sheet stays private.

var LEAD_HEADERS = ['Title', 'Company', 'Location', 'Added', 'Link'];
var KEEP_DAYS = 30;
// The Senders tab starts with these. Add or remove rows there.
var FIRST_SENDERS = [
  ['insightglobal.com', 'Insight Global'], ['aquent.com', 'Aquent'], ['teksystems.com', 'TEKsystems'],
  ['roberthalf.com', 'Robert Half'], ['randstadusa.com', 'Randstad'], ['kforce.com', 'Kforce'],
  ['apexsystems.com', 'Apex Systems'], ['creativecircle.com', 'Creative Circle'],
  ['24seventalent.com', '24 Seven'], ['adecco.com', 'Adecco'], ['kellyservices.com', 'Kelly'],
  ['actalentservices.com', 'Actalent'],
];

function addLeadMenu(menu) {
  menu.addSeparator()
    .addItem('Collect job alerts', 'collectJobLeads')
    .addItem('Collect job alerts every day', 'startDailyLeads')
    .addItem('Stop collecting job alerts', 'stopDailyLeads');
}

function startDailyLeads() {
  stopDailyLeads();
  ScriptApp.newTrigger('collectJobLeads').timeBased().everyDays(1).atHour(6).create();
  note('Job alerts will be collected every morning.');
}

function stopDailyLeads() {
  ScriptApp.getProjectTriggers().forEach(function (t) {
    if (t.getHandlerFunction() === 'collectJobLeads') ScriptApp.deleteTrigger(t);
  });
}

function note(text) {
  var here = SpreadsheetApp.getActiveSpreadsheet();
  if (here) here.toast(text, 'History Filler', 20);
}

// The "Job leads" spreadsheet, made the first time.
function leadBook() {
  var props = PropertiesService.getDocumentProperties();
  var id = props.getProperty('leadBookId');
  if (id) {
    try {
      return SpreadsheetApp.openById(id);
    } catch (e) { /* deleted: make a new one */ }
  }
  var book = SpreadsheetApp.create('Job leads');
  var leads = book.getSheets()[0].setName('Leads');
  leads.getRange(1, 1, 1, LEAD_HEADERS.length).setValues([LEAD_HEADERS]).setFontWeight('bold');
  leads.setFrozenRows(1);
  var senders = book.insertSheet('Senders');
  senders.getRange(1, 1, 1, 2).setValues([['Email domain', 'Name shown']]).setFontWeight('bold');
  senders.getRange(2, 1, FIRST_SENDERS.length, 2).setValues(FIRST_SENDERS);
  props.setProperty('leadBookId', book.getId());
  return book;
}

function collectJobLeads() {
  var book = leadBook();
  var senders = {};
  book.getSheetByName('Senders').getDataRange().getValues().slice(1).forEach(function (r) {
    var domain = String(r[0]).trim().toLowerCase().replace(/^.*@/, '');
    if (/^[a-z0-9.-]+\.[a-z]{2,}$/.test(domain)) senders[domain] = String(r[1]).trim() || domain;
  });
  var domains = Object.keys(senders);
  if (!domains.length) return note('The Senders tab of "Job leads" is empty.');

  var found = [];
  var search = 'from:(' + domains.join(' OR ') + ') newer_than:14d -in:chats';
  GmailApp.search(search, 0, 100).forEach(function (thread) {
    thread.getMessages().forEach(function (m) {
      var company = senderName(m.getFrom(), senders);
      if (!company) return;
      jobsIn(m.getBody()).forEach(function (job) {
        found.push([job.title, company, job.location, m.getDate(), job.link]);
      });
    });
  });

  var added = saveLeads(book.getSheetByName('Leads'), found);
  note('Added ' + added + ' job' + (added === 1 ? '' : 's') + ' to "Job leads": ' + book.getUrl()
    + ' . To search them, share it as "Anyone with the link can view" and add its link in Find jobs.');
  console.log('Job leads: ' + book.getUrl());
}

// The recruiter's name when the address really ends in a listed domain. The
// display name alone is never trusted.
function senderName(from, senders) {
  var address = /<([^<>]+)>\s*$/.exec(String(from));
  var domain = String(address ? address[1] : from).trim().toLowerCase().split('@')[1] || '';
  var hit = Object.keys(senders).filter(function (d) { return domain === d || domain.slice(-d.length - 1) === '.' + d; })[0];
  return hit ? senders[hit] : null;
}

var JOB_WORDS = /\b(artist|designer|developer|engineer|manager|specialist|coordinator|analyst|director|producer|animator|model+er|generalist|compositor|rigger|editor|writer|consultant|administrator|technician|supervisor|lead|architect|representative|assistant|associate|programmer|recruiter|counsel+or|therapist|social worker|case worker|clinician|nurse|instructor|teacher|accountant|advocate)\b/i;
var NOT_A_JOB = /unsubscribe|preferences|privacy|view (all|more|job|in)|see (all|more)|apply|click here|sign ?in|log ?in|refer|profile|account manager says|contact (us|your)|browse|search jobs|follow us/i;

// The job links in one email: a link whose words read like a job title.
function jobsIn(html) {
  var out = [];
  var link = /<a\b[^>]*?\bhref\s*=\s*(["'])(.*?)\1[^>]*>([\s\S]*?)<\/a>/gi;
  var m;
  while ((m = link.exec(String(html)))) {
    var title = plainText(m[3]);
    if (title.length < 5 || title.length > 120 || !JOB_WORDS.test(title) || NOT_A_JOB.test(title)) continue;
    var url = cleanLink(m[2]);
    if (!url) continue;
    // The place is usually written just after the title, before the next link.
    var after = String(html).slice(link.lastIndex, link.lastIndex + 600).split(/<a\b/i)[0];
    var text = plainText(after.replace(/<\/(p|div|td|tr|li|h\d)>|<br\s*\/?>/gi, ' | '));
    var place = /(?:^|[|·•–-])\s*((?:[A-Z][A-Za-z.']+ ?){1,4}, ?[A-Z]{2}\b(?: ?\(?(?:Remote|Hybrid)\)?)?|Remote\b[^|·•]{0,30}|Hybrid\b[^|·•]{0,30})/.exec(text);
    out.push({ title: safeCell(title), location: place ? safeCell(place[1].trim()) : '', link: url });
  }
  return out;
}

function plainText(html) {
  var named = { amp: '&', lt: '<', gt: '>', quot: '"', apos: "'", nbsp: ' ', ndash: '-', mdash: '-', middot: '·', bull: '•' };
  return String(html).replace(/<(style|script)[\s\S]*?<\/\1>/gi, ' ').replace(/<[^>]*>/g, ' ')
    .replace(/&(#x?[0-9a-f]+|[a-z]+);/gi, function (all, code) {
      if (code.charAt(0) !== '#') return named[code.toLowerCase()] || ' ';
      var n = code.charAt(1).toLowerCase() === 'x' ? parseInt(code.slice(2), 16) : parseInt(code.slice(1), 10);
      return n > 0 && n < 65536 ? String.fromCharCode(n) : ' ';
    })
    .replace(/\s+/g, ' ').trim();
}

// Words from an email must never run as a spreadsheet formula.
function safeCell(text) {
  return String(text).replace(/^[\s=+\-@]+/, '');
}

// A secure link with the usual tracking and sign-in extras taken off, since the
// leads sheet is shared by link.
function cleanLink(href) {
  var url = String(href).replace(/&amp;/g, '&').trim().replace(/^http:\/\//i, 'https://');
  if (!/^https:\/\/[^\s"'<>]+$/i.test(url)) return '';
  var parts = url.split('#')[0].split('?');
  var query = (parts[1] || '').split('&').filter(function (p) {
    return p && !/^(utm_[a-z]+|mc_[a-z]+|trk|tracking|email|e|u|uid|user(_?id)?|candidate(_?id)?|contact(_?id)?|token|auth|key|sig|session)=/i.test(p);
  });
  return parts[0] + (query.length ? '?' + query.join('&') : '');
}

// Adds what's new, drops rows older than KEEP_DAYS, newest first.
function saveLeads(sheet, found) {
  var old = sheet.getLastRow() > 1 ? sheet.getRange(2, 1, sheet.getLastRow() - 1, LEAD_HEADERS.length).getValues() : [];
  var cutoff = Date.now() - KEEP_DAYS * 864e5;
  var seen = {};
  var rows = [];
  var added = 0;
  var take = function (row, isNew) {
    var when = new Date(row[3]).getTime();
    if (!(when >= cutoff)) return;
    var job = ('job ' + row[0] + '|' + row[1] + '|' + row[2]).toLowerCase();
    var link = 'link ' + row[4];
    if (seen[job] || seen[link]) return;
    seen[job] = seen[link] = true;
    rows.push(row);
    if (isNew) added++;
  };
  old.forEach(function (row) { take(row, false); });
  found.forEach(function (row) { take(row, true); });
  rows.sort(function (a, b) { return new Date(b[3]) - new Date(a[3]); });
  if (old.length) sheet.getRange(2, 1, old.length, LEAD_HEADERS.length).clearContent();
  if (rows.length) {
    sheet.getRange(2, 1, rows.length, LEAD_HEADERS.length).setValues(rows);
    sheet.getRange(2, 4, rows.length, 1).setNumberFormat('yyyy-mm-dd');
  }
  return added;
}
