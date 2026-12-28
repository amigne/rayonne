import { expect, test, unique } from './fixtures';

test('editing a catalogue from the sidebar, the keyboard and the page', async ({
  person,
  isMobile,
}) => {
  const { page } = person;
  const [one, two] = [unique('One'), unique('Two')];
  await person.createLibrary(one);
  await person.createLibrary(two);
  await person.openSidebar();
  await person.button('combine_libraries').click();
  const creation = person.dialog(person.t('new_catalogue'));
  await creation.getByRole('checkbox', { name: one }).check();
  await creation.getByRole('checkbox', { name: two }).check();
  await creation.getByLabel(person.t('catalogue_name')).fill('Both');
  await creation.getByRole('button', { name: person.t('save') }).click();
  await expect(person.heading('Both')).toBeVisible();

  // Another one is on screen: editing must not select the catalogue.
  await person.openSidebar();
  await page.getByRole('button', { name: one, exact: true }).click();
  await expect(person.heading(one)).toBeVisible();
  await person.openSidebar();
  const label = (name: string) => `${person.t('edit_catalogue')}${person.t('colon')} ${name}`;
  const edit = page.getByRole('button', { name: label('Both'), exact: true });
  if (isMobile) {
    await expect(edit).toHaveCSS('opacity', '1');
    const { width, height } = (await edit.boundingBox())!;
    // Browsers may measure 43.99999.
    expect(Math.round(Math.min(width, height))).toBeGreaterThanOrEqual(44);
    await edit.tap();
  } else {
    await page.getByRole('button', { name: 'Both', exact: true }).focus();
    await page.keyboard.press('Tab');
    await expect(edit).toBeFocused();
    await expect(edit).toHaveCSS('opacity', '1');
    await page.keyboard.press('Enter');
  }
  const dialog = person.dialog(person.t('edit_catalogue'));
  await expect(dialog.getByLabel(person.t('catalogue_name'))).toHaveValue('Both');
  await dialog.getByRole('button', { name: person.t('cancel') }).click();
  await expect(person.heading(one)).toBeVisible();

  await page.getByRole('button', { name: 'Both', exact: true }).click();
  await expect(person.heading('Both')).toBeVisible();
  if (!isMobile) {
    await page.locator('.rail-btn').click();
    await expect(edit).toBeHidden();
  }
  await person.menu('manage', 'edit_catalogue');
  await dialog.getByLabel(person.t('catalogue_name')).fill('Pair');
  await dialog.getByRole('button', { name: person.t('save') }).click();
  await expect(person.heading('Pair')).toBeVisible();
});
