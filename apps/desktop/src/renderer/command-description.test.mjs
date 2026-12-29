import assert from 'node:assert/strict';
import test from 'node:test';
import { describeShellCommand, isDestructiveCommand } from './command-description.ts';

test('translates common developer shell commands into concise plain-language descriptions', () => {
  assert.equal(describeShellCommand('git status'), 'Check Git repository status');
  assert.equal(describeShellCommand('git diff --stat'), 'Inspect Git changes');
  assert.equal(describeShellCommand('git push --force origin main'), 'Force-push Git commits to remote');
  assert.equal(describeShellCommand('pnpm install'), 'Install dependencies with pnpm');
  assert.equal(describeShellCommand('npm run typecheck:web'), 'Run "typecheck:web" check with npm');
  assert.equal(describeShellCommand('pytest tests/test_api.py'), 'Run Python tests with pytest');
  assert.equal(describeShellCommand('python3 -m pytest -q'), 'Run Python tests with pytest');
  assert.equal(describeShellCommand('cargo test --workspace'), 'Run Rust tests with cargo');
  assert.equal(describeShellCommand('docker compose up -d'), 'Start Docker Compose services');
  assert.equal(describeShellCommand('rm -rf dist'), 'Delete "dist" recursively');
  assert.equal(describeShellCommand('mv old.txt new.txt'), 'Move or rename files');
  assert.equal(describeShellCommand('cp -r src backup'), 'Copy directories and files');
  assert.equal(
    describeShellCommand('curl -X POST https://api.example.com/v1/items'),
    'Send POST request to api.example.com'
  );
  assert.equal(describeShellCommand('NODE_ENV=test cd apps/desktop && pnpm test'), 'Run tests with pnpm');
});

test('identifies destructive commands accurately without false positives on safe commands', () => {
  for (const dangerous of [
    'rm -rf /tmp/build',
    'rm -fr dist',
    'git push --force origin main',
    'git push -f origin feat/test',
    'git reset --hard HEAD~1',
    'git clean -fd',
    'git branch -D old-branch',
    'psql -c "DROP TABLE users;"',
    'sqlite3 app.db "DELETE FROM sessions;"',
    'docker system prune -af',
    'kubectl delete pod api-1',
    'chmod -R 777 /var/www',
  ]) {
    assert.equal(isDestructiveCommand(dangerous), true, dangerous);
  }
  for (const safe of [
    'git status',
    'git push origin feat/clean',
    'npm test',
    'pnpm run build',
    'pytest -q',
    'cargo check',
    'ls -la',
    'cp a.txt b.txt',
  ]) {
    assert.equal(isDestructiveCommand(safe), false, safe);
  }
});
