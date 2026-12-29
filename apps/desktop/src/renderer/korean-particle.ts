// Clean-room Korean postposition (조사) selector supporting Hangul syllables,
// digits/numbers, English acronyms/initialisms, and English loanword endings.

export type KoreanParticlePair = '은/는' | '이/가' | '을/를' | '과/와' | '으로/로';

export type FinalSoundKind = 'none' | 'consonant' | 'rieul';

const HANGUL_START = 0xac00;
const HANGUL_END = 0xd7a3;
const RIEUL_JONGSEONG = 8;

// Korean Sino-Korean single-digit final sound:
// 0 영(ㅇ), 1 일(ㄹ), 2 이(-), 3 삼(ㅁ), 4 사(-), 5 오(-), 6 육(ㄱ), 7 칠(ㄹ), 8 팔(ㄹ), 9 구(-)
const DIGIT_FINAL_SOUND: readonly FinalSoundKind[] = [
  'consonant',
  'rieul',
  'none',
  'consonant',
  'none',
  'none',
  'consonant',
  'rieul',
  'rieul',
  'none',
];

// English letter-name final sound when spelled aloud (acronyms/initialisms):
// L (엘) / R (알) -> rieul, M (엠) / N (엔) -> consonant, others end in a vowel.
const ACRONYM_FINAL_SOUND: Readonly<Record<string, FinalSoundKind>> = {
  L: 'rieul',
  R: 'rieul',
  M: 'consonant',
  N: 'consonant',
};

const VOWELS = new Set(['a', 'e', 'i', 'o', 'u', 'y']);
const SILENT_E_M_VOWELS = new Set(['a', 'i', 'o', 'u']);
const STOP_CONSONANTS_AFTER_VOWEL = new Set(['b', 'p', 'c']);
const TRAILING_WRAPPERS_RE = /[\s"'`”’」』)\]}>.,!?;:~…]+$/;
const TRAILING_DIGITS_RE = /(\d+)$/;
const TRAILING_ACRONYM_RE = /(?:^|[^A-Za-z])([A-Z]{1,})$|([A-Z]{2,})$/;
const TRAILING_LATIN_WORD_RE = /([A-Za-z]+)$/;

const DUAL_PARTICLE_MAP: Readonly<Record<string, KoreanParticlePair>> = {
  '은(는)': '은/는',
  '는(은)': '은/는',
  '이(가)': '이/가',
  '가(이)': '이/가',
  '을(를)': '을/를',
  '를(을)': '을/를',
  '과(와)': '과/와',
  '와(과)': '과/와',
  '(으)로': '으로/로',
};

const INLINE_DUAL_RE =
  /([0-9A-Za-z\uAC00-\uD7A3]+["'`”’」』)\]}]*)(은\(는\)|는\(은\)|이\(가\)|가\(이\)|을\(를\)|를\(을\)|과\(와\)|와\(과\)|\(으\)로)/g;

function classifyDigitRun(digits: string): FinalSoundKind {
  const lastDigit = Number(digits[digits.length - 1]);
  if (lastDigit !== 0) return DIGIT_FINAL_SOUND[lastDigit] ?? 'none';
  if (digits.length === 1) return 'consonant'; // 0 -> 영
  // Trailing zeros: 10 (십), 100 (백), 1000 (천), 10^4 (만), 10^8 (억) take 받침;
  // 10^12 (조) ends in a vowel.
  let trailingZeros = 0;
  for (let i = digits.length - 1; i >= 0 && digits[i] === '0'; i -= 1) trailingZeros += 1;
  return trailingZeros >= 12 && trailingZeros % 4 === 0 ? 'none' : 'consonant';
}

function classifyEnglishWord(rawWord: string): FinalSoundKind {
  const word = rawWord.toLowerCase();
  const len = word.length;
  const last = word[len - 1];
  const prev = len >= 2 ? word[len - 2] : '';
  const prev2 = len >= 3 ? word[len - 3] : '';

  if (last === 'l') return 'rieul';
  if (last === 'm' || last === 'n') return 'consonant';
  if (last === 'g' && prev === 'n') return 'consonant';

  if (last === 'e' && len >= 2) {
    if (prev === 'l') return 'rieul';
    if (prev === 'n' && VOWELS.has(prev2)) return 'consonant';
    if (prev === 'm' && SILENT_E_M_VOWELS.has(prev2)) return 'consonant';
    return 'none';
  }

  if (last === 'k') {
    if (prev === 'c' && VOWELS.has(prev2)) return 'consonant';
    return VOWELS.has(prev) ? 'consonant' : 'none';
  }

  if (last === 't') {
    if (!VOWELS.has(prev)) return 'none';
    // Double-o ("root", "boot") reads as -트 in Korean; single vowel + t ("Git", "Commit") takes 받침.
    if (prev === 'o' && prev2 === 'o') return 'none';
    return 'consonant';
  }

  if (STOP_CONSONANTS_AFTER_VOWEL.has(last)) {
    return VOWELS.has(prev) ? 'consonant' : 'none';
  }

  return 'none';
}

/** Classifies the final phonetic ending of `word` for Korean postposition choice. */
export function classifyKoreanFinalSound(word: string): FinalSoundKind {
  const cleaned = word.trim().replace(TRAILING_WRAPPERS_RE, '');
  if (!cleaned) return 'none';

  const lastChar = cleaned[cleaned.length - 1];
  const code = lastChar.charCodeAt(0);
  if (code >= HANGUL_START && code <= HANGUL_END) {
    const jong = (code - HANGUL_START) % 28;
    if (jong === 0) return 'none';
    return jong === RIEUL_JONGSEONG ? 'rieul' : 'consonant';
  }

  const digitMatch = TRAILING_DIGITS_RE.exec(cleaned);
  if (digitMatch) return classifyDigitRun(digitMatch[1]);

  const acronymMatch = TRAILING_ACRONYM_RE.exec(cleaned);
  const acronym = acronymMatch?.[1] ?? acronymMatch?.[2];
  if (acronym) {
    const letter = acronym[acronym.length - 1];
    return ACRONYM_FINAL_SOUND[letter] ?? 'none';
  }

  const latinMatch = TRAILING_LATIN_WORD_RE.exec(cleaned);
  if (latinMatch) return classifyEnglishWord(latinMatch[1]);

  return 'none';
}

/** Selects the Korean particle from `pair` that naturally follows `word`. */
export function selectKoreanParticle(word: string, pair: KoreanParticlePair): string {
  const [withFinal, withoutFinal] = pair.split('/');
  const ending = classifyKoreanFinalSound(word);
  if (pair === '으로/로') return ending === 'consonant' ? withFinal : withoutFinal;
  return ending === 'none' ? withoutFinal : withFinal;
}

/** Appends the appropriate Korean particle directly onto `word`. */
export function withKoreanParticle(word: string, pair: KoreanParticlePair): string {
  return `${word}${selectKoreanParticle(word, pair)}`;
}

/** Resolves inline dual-particle notation (e.g. `Git은(는)`, `"API"이(가)`, `PR(으)로`). */
export function resolveKoreanParticles(text: string): string {
  return text.replace(INLINE_DUAL_RE, (_, head: string, dual: string) => {
    const pair = DUAL_PARTICLE_MAP[dual];
    return pair ? `${head}${selectKoreanParticle(head, pair)}` : `${head}${dual}`;
  });
}
