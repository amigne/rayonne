import { epub, pdf } from './books';
import { expect, test, unique } from './fixtures';

test('describing the issues of a newspaper, then going through them', async ({
  person,
  language,
}) => {
  const { page } = person;
  const french = language === 'fr';
  await person.createLibrary(unique('Kiosk'));
  await person.addBooks(epub('Le Temps', 'Bram Stoker'), pdf('One'), pdf('Two'));

  const edit = async (title: string) => {
    const record = await person.open(title);
    await record.getByRole('button', { name: person.t('edit_metadata') }).click();
    const form = person.dialog(person.t('edit_metadata'));
    const field = (key: string) => form.getByLabel(person.t(key), { exact: true });
    const list = (key: string) =>
      form.locator('label', { hasText: person.t(key) }).locator('select');
    const save = async () => {
      await form.getByRole('button', { name: person.t('save'), exact: true }).click();
    };
    return { form, field, list, save };
  };
  const close = async () => {
    const record = page.getByRole('dialog');
    await record.getByRole('button', { name: person.t('close') }).click();
    await expect(record).toBeHidden();
  };

  // Its title becomes the name of the newspaper.
  const first = await edit('Le Temps');
  await first.form.locator('select').first().selectOption('newspaper');
  await expect(first.field('authors')).toHaveCount(0);
  await expect(first.field('series__newspaper')).toHaveValue('Le Temps');
  await expect(first.field('issue_title')).toHaveValue('');
  await first.list('frequency').selectOption('weekly');
  await first.field('date_kind').selectOption('week');
  await first.field('week').fill('53');
  await first.field('year').fill('2025');
  await first.save();
  // 2025 only has 52 weeks.
  await expect(first.form.getByRole('alert')).toHaveText(person.t('rejected_issue_date_invalid'));
  await first.field('week').fill('11');
  await first.save();
  await expect(first.form).toBeHidden();
  const week = french ? 'semaine 11, 2025' : 'week 11, 2025';
  const record = page.getByRole('dialog');
  await expect(record.getByRole('heading', { level: 2 })).toHaveText(`Le Temps, ${week}`);
  await expect(record).not.toContainText('Bram Stoker');
  await close();

  // The name is suggested, and the frequency known.
  for (const [title, edition] of [
    ['One', 'Lausanne'],
    ['Two', 'Genève'],
  ]) {
    const other = await edit(title);
    await other.form.locator('select').first().selectOption('newspaper');
    await expect(other.form.locator('datalist option[value="Le Temps"]')).toHaveCount(1);
    await other.field('series__newspaper').fill('Le Temps');
    await expect(other.list('frequency')).toHaveValue('weekly');
    await other.field('issue_title').fill('');
    await other.field('issue_number').fill('8');
    await other.field('issue_edition').fill(edition);
    await other.field('date_kind').selectOption('day');
    await other.field('date_day').fill('2026-03-12');
    await other.save();
    await expect(other.form).toBeHidden();
    await close();
  }

  // From one issue to all of them, by year and by month.
  const day = french ? '12 mars 2026, n°\u00a08' : 'March 12, 2026, no.\u00a08';
  await person.open(`Le Temps, ${week}`);
  await record.getByRole('button', { name: 'Le Temps', exact: true }).click();
  await expect(record).toBeHidden();
  const cards = page.locator('.booklist .card__meta');
  await expect(cards).toHaveText([
    `Le Temps, ${week}`,
    new RegExp(`Le Temps, ${day}\\s*Genève`),
    new RegExp(`Le Temps, ${day}\\s*Lausanne`),
  ]);
  const years = page.getByRole('group', { name: person.t('years'), exact: true });
  await expect(years.getByRole('button')).toHaveText([/^2026\s*2$/, /^2025\s*1$/]);
  await years.getByRole('button', { name: '2026' }).click();
  await expect(cards).toHaveCount(2);
  const months = page.getByRole('group', { name: person.t('months'), exact: true });
  const march = months.getByRole('button', { name: french ? 'mars 2026' : 'March 2026' });
  await march.click();
  await expect(march).toHaveAttribute('aria-pressed', 'true');
  await expect(cards).toHaveCount(2);
  await years.getByRole('button', { name: '2025' }).click();
  await expect(cards).toHaveText([`Le Temps, ${week}`]);

  // The search finds an issue by its edition.
  await page.getByRole('searchbox').fill('Lausanne');
  await person.button('clear_filters').click();
  await expect(page.locator('main li .title')).toHaveText([`Le Temps, ${day}`]);
});
