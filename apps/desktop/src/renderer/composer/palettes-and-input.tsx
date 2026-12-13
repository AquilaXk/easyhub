import type React from 'react';
import type { Dispatch, MutableRefObject, ReactNode, RefObject, SetStateAction } from 'react';

import { CapabilityIcon } from '../CapabilityIcon';
import { RoomAskChip, RoomAskPalette, RoomMentionChip } from '../composer-room-ask';
import { skillTitle } from '../composer-skill';
import { MentionPalette, MessageSelectorPalette, SkillMentionPalette, SlashPalette } from '../composer-surfaces';
import { t } from '../i18n';
import type { SettingsSection } from '../slash-commands';
import type { useComposerMessageSelector } from '../use-composer-message-selector';
import type { useComposerPalettes } from '../use-composer-palettes';
import type { useComposerRoomTags } from '../use-composer-room-tags';

type SelectorApi = ReturnType<typeof useComposerMessageSelector>;
type PalettesApi = ReturnType<typeof useComposerPalettes>;
type TagsApi = ReturnType<typeof useComposerRoomTags>;

export function ComposerPalettes({
  anchor,
  selector,
  slash,
  mention,
  skillMention,
  askCandidates,
  tags,
  draftRef,
  setDraft,
  textarea,
  onSendSlash,
  onAskMember,
  onSelectMention,
  onSelectSkillMention,
  onOpenSettings,
}: {
  anchor: RefObject<HTMLFormElement | null>;
  selector: SelectorApi;
  slash: PalettesApi['slash'];
  mention: PalettesApi['mention'];
  skillMention: PalettesApi['skillMention'];
  askCandidates: React.ComponentProps<typeof RoomAskPalette>['members'];
  tags: TagsApi;
  draftRef: MutableRefObject<string>;
  setDraft: Dispatch<SetStateAction<string>>;
  textarea: RefObject<HTMLTextAreaElement | null>;
  onSendSlash: (usage: string) => void;
  onAskMember: (agentId: string) => void;
  onSelectMention: React.ComponentProps<typeof MentionPalette>['onSelect'];
  onSelectSkillMention: React.ComponentProps<typeof SkillMentionPalette>['onSelect'];
  onOpenSettings: (section?: SettingsSection | null) => void;
}) {
  return (
    <>
      {selector.open && (
        <MessageSelectorPalette
          anchor={anchor}
          panel={selector.palette}
          messages={selector.messages}
          index={selector.index}
          setIndex={selector.setIndex}
          onSelect={(id) => void selector.rewindToMessage(id)}
        />
      )}
      {slash.open && (
        <SlashPalette
          anchor={anchor}
          panel={slash.palette}
          commands={slash.commands}
          index={slash.index}
          setIndex={slash.setIndex}
          onSelect={(usage) => {
            // /btw needs a question (and /ask a member): complete the command instead of sending it bare.
            if (usage !== '/btw' && usage !== '/ask') return void onSendSlash(usage);
            draftRef.current = `${usage} `;
            setDraft(`${usage} `);
            textarea.current?.focus();
          }}
        />
      )}
      {askCandidates.length > 0 && !slash.open && (
        <RoomAskPalette anchor={anchor} members={askCandidates} onSelect={onAskMember} />
      )}
      {tags.candidates.length > 0 && (
        <RoomAskPalette anchor={anchor} members={tags.candidates} selected={tags.selected} onSelect={tags.pick} />
      )}
      {mention.open && (
        <MentionPalette
          anchor={anchor}
          panel={mention.palette}
          items={mention.items}
          loading={mention.loading}
          index={mention.index}
          setIndex={mention.setIndex}
          onSelect={onSelectMention}
        />
      )}
      {skillMention.open && (
        <SkillMentionPalette
          anchor={anchor}
          panel={skillMention.palette}
          results={skillMention.results}
          available={skillMention.available}
          query={skillMention.match?.query || ''}
          index={skillMention.index}
          setIndex={skillMention.setIndex}
          onSelect={onSelectSkillMention}
          onOpenSkillSettings={() => onOpenSettings('skills')}
        />
      )}
    </>
  );
}

export function ComposerInputRow({
  askTargets,
  tags,
  selectedSkillName,
  skillHighlightLayer,
  skillHighlightActive,
  textarea,
  draft,
  onTextareaChange,
  onFocus,
  onBlur,
  onPointerDown,
  onSelect,
  onKeyDown,
  onPaste,
  placeholder,
  suggestionText,
  onAcceptSuggestion,
  phone,
  transitioning,
  paletteId,
  paletteOpen,
  activeDescendant,
}: {
  askTargets: React.ComponentProps<typeof RoomAskChip>['members'];
  tags: TagsApi;
  selectedSkillName: string;
  skillHighlightLayer: ReactNode;
  skillHighlightActive: boolean;
  textarea: RefObject<HTMLTextAreaElement | null>;
  draft: string;
  onTextareaChange: (event: React.ChangeEvent<HTMLTextAreaElement>) => void;
  onFocus: () => void;
  onBlur: () => void;
  onPointerDown: () => void;
  onSelect: (event: React.SyntheticEvent<HTMLTextAreaElement>) => void;
  onKeyDown: (event: React.KeyboardEvent<HTMLTextAreaElement>) => void;
  onPaste: (event: React.ClipboardEvent<HTMLTextAreaElement>) => void;
  placeholder: string;
  suggestionText: string;
  onAcceptSuggestion: () => void;
  phone: boolean;
  transitioning: boolean;
  paletteId: string | undefined;
  paletteOpen: boolean;
  activeDescendant: string | undefined;
}) {
  return (
    <div className="composer-input-row">
      {askTargets.length > 0 && <RoomAskChip members={askTargets} />}
      {tags.members.map((member) => (
        <RoomMentionChip key={member.id} member={member} onRemove={() => tags.remove(member.id)} />
      ))}
      {selectedSkillName && (
        <span className="composer-selected-skill">
          <button type="button" onClick={() => textarea.current?.focus()} title={selectedSkillName}>
            <CapabilityIcon name={selectedSkillName} />
            <span>{skillTitle(selectedSkillName)}</span>
          </button>
        </span>
      )}
      <div className="composer-text-field">
        {skillHighlightLayer}
        {/* Autosize is CSS-native (field-sizing: content). Resetting the height and reading scrollHeight in a
            layout effect forced two whole-document synchronous reflows per keystroke on long transcripts. */}
        {/* biome-ignore lint/a11y/useAriaPropsSupportedByRole: the textarea drives the slash/mention popup and reports whether it is open */}
        <textarea
          ref={textarea}
          className={skillHighlightActive ? 'has-skill-mentions' : undefined}
          value={draft}
          onChange={onTextareaChange}
          onFocus={onFocus}
          onBlur={onBlur}
          onPointerDown={onPointerDown}
          onSelect={onSelect}
          onKeyDown={onKeyDown}
          onPaste={onPaste}
          rows={1}
          placeholder={suggestionText || placeholder}
          disabled={transitioning}
          aria-controls={paletteId}
          aria-expanded={paletteOpen}
          aria-activedescendant={activeDescendant}
          aria-label={t('Write a message')}
        />
        {suggestionText && (
          <button
            type="button"
            className="composer-suggestion-accept"
            aria-label={t('Use suggestion')}
            onClick={onAcceptSuggestion}
          >
            {phone ? t('Use') : 'Tab'}
          </button>
        )}
      </div>
    </div>
  );
}
