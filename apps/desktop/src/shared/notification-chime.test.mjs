import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  buildChimeNotes,
  clampChimeVolume,
  classifyNotificationTone,
  playWebAudioChime,
} from './notification-chime.ts';

test('buildChimeNotes drops frequency by one octave and lowers gain on failure', () => {
  const okNotes = buildChimeNotes({ ok: true, volume: 100 });
  const errNotes = buildChimeNotes({ ok: false, volume: 100 });
  assert.equal(okNotes.length, 2);
  assert.equal(errNotes.length, 2);

  for (let i = 0; i < okNotes.length; i += 1) {
    assert.ok(
      Math.abs(errNotes[i].frequencyHz - okNotes[i].frequencyHz * 0.5) < 0.02,
      `note ${i} frequency should halve on error`
    );
    assert.ok(errNotes[i].peakGain < okNotes[i].peakGain, `note ${i} gain should decrease on error`);
  }

  assert.deepEqual(buildChimeNotes({ ok: true, volume: 0 }), []);
  assert.equal(clampChimeVolume(-5), 0);
  assert.equal(clampChimeVolume(140), 100);
  assert.equal(clampChimeVolume(Number.NaN), 100);
});

test('classifyNotificationTone distinguishes ok and error notification text', () => {
  assert.equal(classifyNotificationTone({ title: 'Lead', body: 'Tests passed.' }), 'ok');
  assert.equal(classifyNotificationTone({ title: 'Build failed', body: 'Exit code 1' }), 'error');
  assert.equal(classifyNotificationTone({ title: 'Connection lost', body: 'Retrying...' }), 'error');
});

test('playWebAudioChime schedules sine oscillators, applies gain envelopes, and closes context', async () => {
  const oscillators = [];
  const gains = [];
  let resumed = false;
  let closed = false;
  let closeDelayMs = 0;
  let runClose = null;

  const fakeContext = {
    currentTime: 10,
    state: 'suspended',
    destination: { id: 'dest' },
    async resume() {
      resumed = true;
    },
    async close() {
      closed = true;
    },
    createOscillator() {
      const osc = {
        type: 'square',
        freqCalls: [],
        frequency: {
          setValueAtTime(v, t) {
            osc.freqCalls.push([v, t]);
          },
        },
        connected: [],
        connect(dest) {
          this.connected.push(dest);
        },
        started: null,
        stopped: null,
        start(t) {
          this.started = t;
        },
        stop(t) {
          this.stopped = t;
        },
      };
      oscillators.push(osc);
      return osc;
    },
    createGain() {
      const g = {
        events: [],
        gain: {
          setValueAtTime(v, t) {
            g.events.push(['set', v, t]);
          },
          linearRampToValueAtTime(v, t) {
            g.events.push(['lin', v, t]);
          },
          exponentialRampToValueAtTime(v, t) {
            g.events.push(['exp', v, t]);
          },
        },
        connected: [],
        connect(dest) {
          this.connected.push(dest);
        },
      };
      gains.push(g);
      return g;
    },
  };

  const result = await playWebAudioChime({
    ok: false,
    volume: 60,
    createAudioContext: () => fakeContext,
    scheduleClose: (fn, ms) => {
      runClose = fn;
      closeDelayMs = ms;
    },
  });

  assert.equal(result, 'played');
  assert.equal(resumed, true);
  assert.equal(oscillators.length, 2);
  assert.equal(oscillators[0].type, 'sine');
  assert.equal(oscillators[1].type, 'sine');
  assert.equal(oscillators[0].freqCalls[0][0], 523.25);
  assert.equal(oscillators[1].freqCalls[0][0], 659.25);
  assert.equal(gains.length, 2);
  assert.ok(closeDelayMs >= 350);
  assert.equal(closed, false);
  runClose();
  assert.equal(closed, true);

  assert.equal(await playWebAudioChime({ volume: 0 }), 'suppressed:volume-muted');
  assert.equal(await playWebAudioChime({ createAudioContext: () => null }), 'unsupported');
});
