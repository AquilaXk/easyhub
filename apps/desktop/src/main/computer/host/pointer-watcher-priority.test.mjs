import assert from 'node:assert/strict';
import { constants as osConstants } from 'node:os';
import test from 'node:test';

import {
  elevatePointerWatcherPriority,
  resolveOsPriorityValue,
  restorePointerWatcherPriority,
  WINDOWS_PRIORITY_CLASS,
  windowsPriorityClassFor,
} from './pointer-watcher-priority.ts';

test('elevatePointerWatcherPriority sets PRIORITY_ABOVE_NORMAL on Windows and maps Win32 priority classes', () => {
  const calls = [];
  const result = elevatePointerWatcherPriority({
    pid: 4321,
    platform: 'win32',
    setPriorityImpl: (pid, priority) => calls.push({ pid, priority }),
  });

  assert.equal(result.applied, true);
  assert.equal(result.reason, 'elevated');
  assert.equal(result.priority, osConstants.priority.PRIORITY_ABOVE_NORMAL);
  assert.equal(result.windowsPriorityClass, WINDOWS_PRIORITY_CLASS.ABOVE_NORMAL);
  assert.deepEqual(calls, [{ pid: 4321, priority: osConstants.priority.PRIORITY_ABOVE_NORMAL }]);

  assert.equal(windowsPriorityClassFor('normal'), WINDOWS_PRIORITY_CLASS.NORMAL);
  assert.equal(windowsPriorityClassFor('above-normal'), WINDOWS_PRIORITY_CLASS.ABOVE_NORMAL);
  assert.equal(windowsPriorityClassFor('high'), WINDOWS_PRIORITY_CLASS.HIGH);
  assert.equal(resolveOsPriorityValue('high'), osConstants.priority.PRIORITY_HIGH);
});

test('elevatePointerWatcherPriority applies best-effort priority on macOS/Linux and never throws on EACCES/EPERM/ESRCH', () => {
  const denied = elevatePointerWatcherPriority({
    pid: 0,
    platform: 'linux',
    setPriorityImpl: () => {
      const error = new Error('permission denied');
      error.code = 'EACCES';
      throw error;
    },
  });
  assert.equal(denied.applied, false);
  assert.equal(denied.reason, 'permission-denied');
  assert.equal(denied.errorCode, 'EACCES');
  assert.equal(denied.windowsPriorityClass, null);

  const eperm = elevatePointerWatcherPriority({
    pid: 0,
    platform: 'darwin',
    setPriorityImpl: () => {
      const error = new Error('not permitted');
      error.code = 'EPERM';
      throw error;
    },
  });
  assert.equal(eperm.applied, false);
  assert.equal(eperm.reason, 'permission-denied');
  assert.equal(eperm.errorCode, 'EPERM');

  const gone = elevatePointerWatcherPriority({
    pid: 999999,
    platform: 'darwin',
    setPriorityImpl: () => {
      const error = new Error('no such process');
      error.code = 'ESRCH';
      throw error;
    },
  });
  assert.equal(gone.applied, false);
  assert.equal(gone.reason, 'process-gone');
  assert.equal(gone.errorCode, 'ESRCH');
});

test('elevatePointerWatcherPriority rejects invalid PIDs and restorePointerWatcherPriority resets to normal', () => {
  const invalid = elevatePointerWatcherPriority({ pid: -1 });
  assert.equal(invalid.applied, false);
  assert.equal(invalid.reason, 'invalid-pid');

  const calls = [];
  const restored = restorePointerWatcherPriority({
    pid: 0,
    platform: 'win32',
    setPriorityImpl: (pid, priority) => calls.push({ pid, priority }),
  });
  assert.equal(restored.applied, true);
  assert.equal(restored.reason, 'restored');
  assert.equal(restored.priority, osConstants.priority.PRIORITY_NORMAL);
  assert.equal(restored.windowsPriorityClass, WINDOWS_PRIORITY_CLASS.NORMAL);
  assert.deepEqual(calls, [{ pid: 0, priority: osConstants.priority.PRIORITY_NORMAL }]);
});
