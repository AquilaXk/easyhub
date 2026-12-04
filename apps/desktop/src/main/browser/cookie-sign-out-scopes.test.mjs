import assert from 'node:assert/strict';
import test from 'node:test';
import { signOutCookieMatcher } from './cookie-sign-out-scopes.ts';

test('a sign-out matches cookies that can reach the site without matching unrelated hosts', () => {
  const blocked = signOutCookieMatcher(['login.example.test']);
  const cookies = [
    'login.example.test',
    '.sub.login.example.test',
    '.example.test',
    'example.test',
    'sibling.example.test',
    'notlogin.example.test',
    'login.example.test.invalid',
  ];
  assert.deepEqual(
    cookies.filter((domain) => !blocked(domain)),
    ['example.test', 'sibling.example.test', 'notlogin.example.test', 'login.example.test.invalid']
  );
});
