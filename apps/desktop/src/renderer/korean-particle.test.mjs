import assert from 'node:assert/strict';
import test from 'node:test';
import {
  classifyKoreanFinalSound,
  resolveKoreanParticles,
  selectKoreanParticle,
  withKoreanParticle,
} from './korean-particle.ts';

test('selects accurate particles for Korean Hangul syllables including rieul', () => {
  assert.equal(withKoreanParticle('나비', '은/는'), '나비는');
  assert.equal(withKoreanParticle('나비', '이/가'), '나비가');
  assert.equal(withKoreanParticle('나비', '을/를'), '나비를');
  assert.equal(withKoreanParticle('나비', '과/와'), '나비와');
  assert.equal(withKoreanParticle('나비', '으로/로'), '나비로');

  assert.equal(withKoreanParticle('봄', '은/는'), '봄은');
  assert.equal(withKoreanParticle('봄', '이/가'), '봄이');
  assert.equal(withKoreanParticle('봄', '을/를'), '봄을');
  assert.equal(withKoreanParticle('봄', '과/와'), '봄과');
  assert.equal(withKoreanParticle('봄', '으로/로'), '봄으로');

  assert.equal(withKoreanParticle('서울', '은/는'), '서울은');
  assert.equal(withKoreanParticle('서울', '으로/로'), '서울로');
});

test('selects accurate particles for English words and brand names', () => {
  assert.equal(withKoreanParticle('Git', '은/는'), 'Git은');
  assert.equal(withKoreanParticle('Git', '이/가'), 'Git이');
  assert.equal(withKoreanParticle('Git', '으로/로'), 'Git으로');

  assert.equal(withKoreanParticle('EasyHub', '은/는'), 'EasyHub은');
  assert.equal(withKoreanParticle('EasyHub', '이/가'), 'EasyHub이');
  assert.equal(withKoreanParticle('EasyHub', '을/를'), 'EasyHub을');

  assert.equal(withKoreanParticle('Claude', '은/는'), 'Claude는');
  assert.equal(withKoreanParticle('Claude', '이/가'), 'Claude가');
  assert.equal(withKoreanParticle('Gemini', '은/는'), 'Gemini는');
  assert.equal(withKoreanParticle('Gemini', '이/가'), 'Gemini가');

  assert.equal(withKoreanParticle('Terminal', '으로/로'), 'Terminal로');
  assert.equal(withKoreanParticle('File', '은/는'), 'File은');
  assert.equal(withKoreanParticle('File', '으로/로'), 'File로');
  assert.equal(withKoreanParticle('Chrome', '은/는'), 'Chrome은');
  assert.equal(withKoreanParticle('Docker', '은/는'), 'Docker는');
  assert.equal(withKoreanParticle('React', '은/는'), 'React는');
  assert.equal(withKoreanParticle('Python', '은/는'), 'Python은');
  assert.equal(withKoreanParticle('Rust', '은/는'), 'Rust는');
  assert.equal(withKoreanParticle('Commit', '이/가'), 'Commit이');
  assert.equal(withKoreanParticle('Root', '은/는'), 'Root는');
});

test('selects accurate particles for English acronyms and initialisms', () => {
  assert.equal(withKoreanParticle('API', '은/는'), 'API는');
  assert.equal(withKoreanParticle('API', '이/가'), 'API가');
  assert.equal(withKoreanParticle('MCP', '은/는'), 'MCP는');
  assert.equal(withKoreanParticle('SSH', '은/는'), 'SSH는');
  assert.equal(withKoreanParticle('PR', '은/는'), 'PR은');
  assert.equal(withKoreanParticle('PR', '이/가'), 'PR이');
  assert.equal(withKoreanParticle('PR', '으로/로'), 'PR로');
  assert.equal(withKoreanParticle('URL', '은/는'), 'URL은');
  assert.equal(withKoreanParticle('URL', '으로/로'), 'URL로');
  assert.equal(withKoreanParticle('LLM', '은/는'), 'LLM은');
  assert.equal(withKoreanParticle('JSON', '을/를'), 'JSON을');
  assert.equal(withKoreanParticle('openPR', '을/를'), 'openPR을');
  assert.equal(withKoreanParticle('myAPI', '는/은'.replace('는/은', '은/는')), 'myAPI는');
});

test('selects accurate particles for numbers and quoted tokens', () => {
  assert.equal(withKoreanParticle('10', '은/는'), '10은');
  assert.equal(withKoreanParticle('10', '이/가'), '10이');
  assert.equal(withKoreanParticle('2', '은/는'), '2는');
  assert.equal(withKoreanParticle('2', '이/가'), '2가');
  assert.equal(withKoreanParticle('1', '으로/로'), '1로');
  assert.equal(withKoreanParticle('3', '으로/로'), '3으로');
  assert.equal(withKoreanParticle('7', '으로/로'), '7로');
  assert.equal(withKoreanParticle('0', '은/는'), '0은');
  assert.equal(withKoreanParticle('v10', '은/는'), 'v10은');
  assert.equal(withKoreanParticle('v2', '은/는'), 'v2는');
  assert.equal(withKoreanParticle('1000000000000', '은/는'), '1000000000000는');

  assert.equal(selectKoreanParticle('"Git"', '은/는'), '은');
  assert.equal(selectKoreanParticle('"API"', '이/가'), '가');
  assert.equal(classifyKoreanFinalSound(''), 'none');
  assert.equal(classifyKoreanFinalSound('   '), 'none');
});

test('resolves inline dual-particle prose cleanly', () => {
  assert.equal(
    resolveKoreanParticles('EasyHub은(는) Git을(를) 통해 PR(으)로 변경 사항을 올리고 API이(가) 응답합니다.'),
    'EasyHub은 Git을 통해 PR로 변경 사항을 올리고 API가 응답합니다.'
  );
  assert.equal(
    resolveKoreanParticles('"Claude"은(는) "MCP"와(과) 연결되어 10은(는) 통과하고 2은(는) 건너뜁니다.'),
    '"Claude"는 "MCP"와 연결되어 10은 통과하고 2는 건너뜁니다.'
  );
});
