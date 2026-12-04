import assert from 'node:assert/strict';
import test from 'node:test';

import {
  CSV_MAX_BYTES,
  CSV_MAX_COLUMNS,
  CSV_MAX_FIELD_CHARS,
  CSV_MAX_ROWS,
  decodePasswordCsv,
  parsePasswordCsv,
  sniffPasswordCsvFormat,
  PasswordCsvError,
} from './password-csv.ts';

const HEADER = 'name,url,username,password,note';

test("Chrome's export becomes vault entries, with the note and without the label column", () => {
  const { entries, malformed, format } = parsePasswordCsv(
    `${HEADER}\r\nexample.test,https://example.test/login,sample,pw-1,work account\r\nother.test,https://other.test/,user2,pw-2,\r\n`
  );
  assert.equal(malformed, 0);
  assert.equal(format, 'chrome');
  assert.deepEqual(entries, [
    { url: 'https://example.test/login', username: 'sample', password: 'pw-1', note: 'work account' },
    { url: 'https://other.test/', username: 'user2', password: 'pw-2' },
  ]);
});

test('quoted fields keep commas, doubled quotes and line breaks', () => {
  const { entries } = parsePasswordCsv(`${HEADER}\nx,https://q.test/,"a,b","p""w\nd","line1\r\nline2"\n`);
  assert.deepEqual(entries, [{ url: 'https://q.test/', username: 'a,b', password: 'p"w\nd', note: 'line1\r\nline2' }]);
});

test('a byte order mark, LF-only endings, a missing final newline and a reordered header all parse', () => {
  const { entries } = parsePasswordCsv(
    '﻿password,note,USERNAME,Url\npw,,me,https://r.test/\nlast,,you,https://r.test/2'
  );
  assert.deepEqual(
    entries.map((entry) => [entry.url, entry.username, entry.password]),
    [
      ['https://r.test/', 'me', 'pw'],
      ['https://r.test/2', 'you', 'last'],
    ]
  );
});

test('an export without a note column is accepted and blank lines are skipped', () => {
  const { entries } = parsePasswordCsv('name,url,username,password\n\nsite,https://n.test/,u,p\n\n');
  assert.deepEqual(entries, [{ url: 'https://n.test/', username: 'u', password: 'p' }]);
});

test('rows with the wrong width or a missing field are counted, not imported', () => {
  const { entries, malformed } = parsePasswordCsv(
    `${HEADER}\ns,https://a.test/,u,p,\ns,https://b.test/,u,p\ns,,u,p,\ns,https://c.test/,,p,\ns,https://d.test/,u,,\ns,https://e.test/,u,p,x,y\n`
  );
  assert.equal(entries.length, 1);
  assert.equal(malformed, 5);
});

test('a file whose header is no known export is refused', () => {
  assert.throws(() => parsePasswordCsv('a,b,c\n1,2,3\n'), PasswordCsvError);
  assert.throws(() => parsePasswordCsv('url,username,password\nhttps://a.test/,u,p\n'), /not a password export/);
  assert.throws(() => parsePasswordCsv('name,address,secret\n1,2,3\n'), /not a password export/);
  assert.throws(() => parsePasswordCsv(''), /empty/);
  assert.deepEqual(parsePasswordCsv(HEADER), { entries: [], malformed: 0, format: 'chrome' });
});

test('an unterminated quote fails the whole file', () => {
  assert.throws(() => parsePasswordCsv(`${HEADER}\ns,https://a.test/,u,"never closed,x\n`), /inside a quoted field/);
});

test('stray quotes are refused instead of guessed at', () => {
  assert.throws(() => parsePasswordCsv(`${HEADER}\ns,https://a.test/,u,pa"ss,\n`), /quote inside an unquoted field/);
  assert.throws(() => parsePasswordCsv(`${HEADER}\ns,https://a.test/,u,"pass"x,\n`), /after a closing quote/);
});

test('a field over the length cap fails the file', () => {
  const huge = 'x'.repeat(CSV_MAX_FIELD_CHARS + 1);
  assert.throws(() => parsePasswordCsv(`${HEADER}\ns,https://a.test/,u,${huge},\n`), /field that is too long/);
  assert.throws(() => parsePasswordCsv(`${HEADER}\ns,https://a.test/,u,"${huge}",\n`), /field that is too long/);
  const limit = 'y'.repeat(CSV_MAX_FIELD_CHARS);
  assert.equal(
    parsePasswordCsv(`${HEADER}\ns,https://a.test/,u,${limit},\n`).entries[0].password.length,
    CSV_MAX_FIELD_CHARS
  );
});

test('too many columns or rows fail the file', () => {
  assert.throws(() => parsePasswordCsv(`${','.repeat(CSV_MAX_COLUMNS)}\n`), /too many columns/);
  const rows = `${HEADER}\n${'s,https://a.test/,u,p,\n'.repeat(CSV_MAX_ROWS + 1)}`;
  assert.throws(() => parsePasswordCsv(rows), /too many rows/);
  const atCap = `${HEADER}\n${'s,https://a.test/,u,p,\n'.repeat(CSV_MAX_ROWS)}`;
  assert.equal(parsePasswordCsv(atCap).entries.length, CSV_MAX_ROWS);
});

test('an oversized or non-UTF-8 file is refused before parsing', () => {
  assert.throws(() => decodePasswordCsv(new Uint8Array(CSV_MAX_BYTES + 1)), /too large/);
  assert.throws(() => decodePasswordCsv(Uint8Array.from([0x6e, 0xff, 0xfe])), /UTF-8/);
  assert.equal(decodePasswordCsv(Buffer.from('비밀번호', 'utf8')), '비밀번호');
});

const FORMATS = [
  {
    format: 'chrome',
    text: 'name,url,username,password,note\nEdge Site,https://edge.test/,e-user,e-pw,edge note\n',
    expected: { url: 'https://edge.test/', username: 'e-user', password: 'e-pw', note: 'edge note' },
  },
  {
    format: 'firefox',
    text:
      '"url","username","password","httpRealm","formActionOrigin","guid","timeCreated","timeLastUsed","timePasswordChanged"\n' +
      '"https://fx.test","f-user","f-pw","","https://fx.test","{guid}","1","2","3"\n',
    expected: { url: 'https://fx.test', username: 'f-user', password: 'f-pw' },
  },
  {
    format: 'bitwarden',
    text:
      'folder,favorite,type,name,notes,fields,reprompt,login_uri,login_username,login_password,login_totp\n' +
      ',,login,Bw,bw note,,0,"https://bw.test/\nhttps://other.test/",b-user,b-pw,JBSWY3DPEHPK3PXP\n' +
      ',,note,Secret note,only text,,0,,,,\n' +
      ',,card,Card,,,0,,,,\n',
    expected: {
      url: 'https://bw.test/',
      username: 'b-user',
      password: 'b-pw',
      note: 'bw note',
      totpSecret: 'JBSWY3DPEHPK3PXP',
    },
  },
  {
    format: '1password',
    text: 'Title,Url,Username,Password,OTPAuth,Favorite,Archived,Tags,Notes,Type\nOne,one.test,o-user,o-pw,,0,0,,op note,Login\n',
    expected: { url: 'https://one.test', username: 'o-user', password: 'o-pw', note: 'op note' },
  },
  {
    format: '1password',
    text: 'Title,Website,Username,Password,Notes,Type,Folder\nOld,https://old.test/,o7-user,o7-pw,,Login,\n',
    expected: { url: 'https://old.test/', username: 'o7-user', password: 'o7-pw' },
  },
  {
    format: 'lastpass',
    text:
      'url,username,password,totp,extra,name,grouping,fav\nhttps://lp.test/,l-user,l-pw,,lp note,Lp,Work,0\n' +
      'http://sn,,,,secure note body,Note,,0\n',
    expected: { url: 'https://lp.test/', username: 'l-user', password: 'l-pw', note: 'lp note' },
    malformed: 1,
  },
];

for (const { format, text, expected, malformed = 0 } of FORMATS) {
  test(`a ${format} export maps its columns`, () => {
    const parsed = parsePasswordCsv(text);
    assert.equal(parsed.format, format);
    assert.equal(parsed.malformed, malformed);
    assert.deepEqual(parsed.entries, [expected]);
    assert.equal(sniffPasswordCsvFormat(Buffer.from(text)), format);
  });
}

test('the format comes from the header, not from a file name or the data', () => {
  assert.equal(sniffPasswordCsvFormat(Buffer.from('a,b,c\n1,2,3\n')), undefined);
  assert.equal(sniffPasswordCsvFormat(Buffer.from('')), undefined);
  assert.equal(sniffPasswordCsvFormat(Buffer.from('\u{feff}name,url,username,password,note')), 'chrome');
  // A header cut off mid-record is not a header.
  assert.equal(sniffPasswordCsvFormat(Buffer.from('name,url,"user')), undefined);
  assert.equal(sniffPasswordCsvFormat(Uint8Array.from([0xff, 0xfe, 0x00])), undefined);
});
