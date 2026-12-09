// SPDX-License-Identifier: Apache-2.0

import { Check, ListFilter, X } from 'lucide-react';
import { useId } from 'react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';

interface TableWhereBarProps {
  draft: string;
  applied: string;
  error?: string;
  onChange: (value: string) => void;
  onApply: () => void;
  onClear: () => void;
}

export function TableWhereBar({
  draft,
  applied,
  error,
  onChange,
  onApply,
  onClear,
}: TableWhereBarProps) {
  const { t } = useTranslation();
  const inputId = useId();
  const hintId = useId();

  return (
    <form
      className="shrink-0 space-y-1 border-b border-border bg-muted/15 px-3 py-2"
      onSubmit={event => {
        event.preventDefault();
        onApply();
      }}
    >
      <div className="flex min-w-0 items-center gap-2">
        <label
          htmlFor={inputId}
          className="flex shrink-0 items-center gap-1.5 font-mono text-xs font-semibold text-foreground"
        >
          <ListFilter size={14} aria-hidden="true" />
          WHERE
        </label>
        <Input
          id={inputId}
          aria-describedby={hintId}
          aria-invalid={Boolean(error)}
          autoComplete="off"
          spellCheck={false}
          value={draft}
          onChange={event => onChange(event.target.value)}
          placeholder="status = 'ACTIVE' AND balance > 50000000"
          className="h-7 min-w-0 flex-1 font-mono text-xs focus-visible:ring-inset"
        />
        <Button type="submit" variant="outline" size="sm" className="h-7 shrink-0 gap-1.5">
          <Check size={14} aria-hidden="true" />
          {t('tableWhere.apply')}
        </Button>
        <Button
          type="button"
          variant="ghost"
          size="icon"
          className="size-7 shrink-0"
          aria-label={t('tableWhere.clear')}
          title={t('tableWhere.clear')}
          disabled={!draft && !applied}
          onClick={onClear}
        >
          <X size={14} aria-hidden="true" />
        </Button>
      </div>
      <div id={hintId} className="min-w-0 text-xs text-muted-foreground">
        {error ? (
          <span role="alert" className="text-error">
            {t(`tableWhere.errors.${error}`)}
          </span>
        ) : (
          <span>{t('tableWhere.hint')}</span>
        )}
        {applied && draft.trim() !== applied && (
          <span className="ml-2 block truncate font-mono" title={applied}>
            {t('tableWhere.active')}: {applied}
          </span>
        )}
      </div>
    </form>
  );
}
