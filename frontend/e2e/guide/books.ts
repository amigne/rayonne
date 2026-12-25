import type { Browser } from '@playwright/test';
import type { Locale } from '../../src/lib/i18n';
import { zip, type Sample } from '../books';

interface Work {
  title: string;
  author: string;
  year: number;
  tags: string[];
  about: string;
  /** Its first words. */
  text: string;
  /** The next paragraphs, for the one that is opened. */
  more?: string[];
  colour: string;
}

/**
 * Works in the public domain, also in these translations. Only their first words are
 * used, and their covers are drawn below: the illustrations can be redistributed.
 */
export const works: Record<Locale, Work[]> = {
  fr: [
    {
      title: 'Vingt mille lieues sous les mers',
      author: 'Jules Verne',
      year: 1870,
      tags: ['Aventure', 'Mer'],
      about: 'Un savant, son domestique et un harponneur à bord du sous-marin du capitaine Nemo.',
      text: 'L’année 1866 fut marquée par un événement bizarre, un phénomène inexpliqué et inexplicable que personne n’a sans doute oublié.',
      more: [
        'Sans parler des rumeurs qui agitaient les populations des ports et surexcitaient l’esprit public à l’intérieur des continents, les gens de mer furent particulièrement émus.',
        'En effet, depuis quelque temps, plusieurs navires s’étaient rencontrés sur mer avec « une chose énorme », un objet long, fusiforme, parfois phosphorescent, infiniment plus vaste et plus rapide qu’une baleine.',
      ],
      colour: '#17495c',
    },
    {
      title: 'Le Tour du monde en quatre-vingts jours',
      author: 'Jules Verne',
      year: 1872,
      tags: ['Aventure', 'Voyage'],
      about: 'Phileas Fogg parie qu’il fera le tour du monde en quatre-vingts jours.',
      text: 'En l’année 1872, la maison portant le numéro 7 de Saville-row, Burlington Gardens, était habitée par Phileas Fogg.',
      colour: '#a3512b',
    },
    {
      title: 'Les Trois Mousquetaires',
      author: 'Alexandre Dumas',
      year: 1844,
      tags: ['Aventure', 'Histoire'],
      about: 'D’Artagnan arrive à Paris et se lie avec Athos, Porthos et Aramis.',
      text: 'Le premier lundi du mois d’avril 1625, le bourg de Meung semblait être dans une révolution entière.',
      colour: '#7b2131',
    },
    {
      title: 'Madame Bovary',
      author: 'Gustave Flaubert',
      year: 1857,
      tags: ['Classique'],
      about: 'Emma Bovary cherche à fuir l’ennui de la vie de province.',
      text: 'Nous étions à l’étude, quand le Proviseur entra, suivi d’un nouveau habillé en bourgeois et d’un garçon de classe qui portait un grand pupitre.',
      colour: '#5d4a73',
    },
    {
      title: 'Germinal',
      author: 'Émile Zola',
      year: 1885,
      tags: ['Classique'],
      about: 'Une grève de mineurs dans le nord de la France.',
      text: 'Dans la plaine rase, sous la nuit sans étoiles, un homme suivait seul la grande route de Marchiennes à Montsou.',
      colour: '#2d2f36',
    },
    {
      title: 'Candide',
      author: 'Voltaire',
      year: 1759,
      tags: ['Conte', 'Philosophie'],
      about: 'Un jeune homme découvre que tout ne va pas pour le mieux.',
      text: 'Il y avait en Vestphalie, dans le château de monsieur le baron de Thunder-ten-tronckh, un jeune garçon à qui la nature avait donné les mœurs les plus douces.',
      colour: '#3f6b45',
    },
  ],
  en: [
    {
      title: 'Twenty Thousand Leagues Under the Sea',
      author: 'Jules Verne',
      year: 1872,
      tags: ['Adventure', 'Sea'],
      about: 'A scholar, his servant and a harpooner aboard the submarine of Captain Nemo.',
      text: 'The year 1866 was signalised by a remarkable incident, a mysterious and puzzling phenomenon, which doubtless no one has yet forgotten.',
      more: [
        'Not to mention rumours which agitated the maritime population and excited the public mind, even in the interior of continents, seafaring men were particularly excited.',
        'For some time past vessels had been met by “an enormous thing,” a long object, spindle-shaped, occasionally phosphorescent, and infinitely larger and more rapid in its movements than a whale.',
      ],
      colour: '#17495c',
    },
    {
      title: 'Around the World in Eighty Days',
      author: 'Jules Verne',
      year: 1873,
      tags: ['Adventure', 'Travel'],
      about: 'Phileas Fogg bets that he can go around the world in eighty days.',
      text: 'Mr. Phileas Fogg lived, in 1872, at No. 7, Saville Row, Burlington Gardens, the house in which Sheridan died in 1814.',
      colour: '#a3512b',
    },
    {
      title: 'Alice’s Adventures in Wonderland',
      author: 'Lewis Carroll',
      year: 1865,
      tags: ['Tale'],
      about: 'A girl follows a rabbit down its hole.',
      text: 'Alice was beginning to get very tired of sitting by her sister on the bank, and of having nothing to do.',
      colour: '#7b2131',
    },
    {
      title: 'Pride and Prejudice',
      author: 'Jane Austen',
      year: 1813,
      tags: ['Classic'],
      about: 'Elizabeth Bennet and Mr. Darcy misjudge each other.',
      text: 'It is a truth universally acknowledged, that a single man in possession of a good fortune, must be in want of a wife.',
      colour: '#5d4a73',
    },
    {
      title: 'Moby-Dick',
      author: 'Herman Melville',
      year: 1851,
      tags: ['Adventure', 'Sea'],
      about: 'Captain Ahab hunts the white whale.',
      text: 'Call me Ishmael. Some years ago, never mind how long precisely, I thought I would sail about a little and see the watery part of the world.',
      colour: '#2d2f36',
    },
    {
      title: 'The Time Machine',
      author: 'H. G. Wells',
      year: 1895,
      tags: ['Science fiction'],
      about: 'An inventor travels to the distant future.',
      text: 'The Time Traveller (for so it will be convenient to speak of him) was expounding a recondite matter to us.',
      colour: '#3f6b45',
    },
  ],
};

/** The files of these books, with their covers. */
export async function samples(browser: Browser, language: Locale): Promise<Sample[]> {
  const page = await browser.newPage({ viewport: { width: 400, height: 600 } });
  const files: Sample[] = [];
  for (const [index, work] of works[language].entries()) {
    await page.setContent(`<body style="margin:0"><div style="box-sizing:border-box;height:600px;
      padding:60px 36px;background:${work.colour};color:#fdf6ea;font-family:Georgia,serif;
      display:flex;flex-direction:column;justify-content:space-between;text-align:center;
      box-shadow:inset 0 0 0 14px ${work.colour},inset 0 0 0 16px #fdf6ea99">
      <div style="font-size:22px">${work.author}</div>
      <div style="font-size:42px;line-height:1.15">${work.title}</div>
      <div style="font-size:18px">${work.year}</div></div></body>`);
    files.push(epub(work, index, language, await page.screenshot({ type: 'jpeg', quality: 85 })));
  }
  await page.close();
  return files;
}

const CHAPTERS = 3;

function epub(work: Work, index: number, language: Locale, cover: Buffer): Sample {
  const numbers = Array.from({ length: CHAPTERS }, (_, i) => i + 1);
  const name = (n: number) => `${language === 'fr' ? 'Chapitre' : 'Chapter'} ${n}`;
  const text = [work.text, ...(work.more ?? [])].map((p) => `<p>${p}</p>`).join('');
  const page = (body: string) => `<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<head><title>${work.title}</title></head><body>${body}</body></html>`;
  const items = numbers
    .map((n) => `<item id="c${n}" href="c${n}.xhtml" media-type="application/xhtml+xml"/>`)
    .join('');
  const content = `<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="id">urn:uuid:00000000-0000-4000-8000-00000000000${index}</dc:identifier><dc:title>${work.title}</dc:title>
<dc:creator>${work.author}</dc:creator><dc:language>${language}</dc:language>
<dc:description>${work.about}</dc:description><dc:date>${work.year}</dc:date>
${work.tags.map((tag) => `<dc:subject>${tag}</dc:subject>`).join('')}
<meta property="dcterms:modified">2026-01-01T00:00:00Z</meta></metadata>
<manifest><item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
<item id="cover" href="cover.jpg" media-type="image/jpeg" properties="cover-image"/>${items}
</manifest><spine>${numbers.map((n) => `<itemref idref="c${n}"/>`).join('')}</spine></package>`;
  const links = numbers.map((n) => `<li><a href="c${n}.xhtml">${name(n)}</a></li>`).join('');
  return {
    name: `${work.title}.epub`,
    mimeType: 'application/epub+zip',
    buffer: zip([
      ['mimetype', 'application/epub+zip'],
      [
        'META-INF/container.xml',
        `<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>
<rootfile full-path="book.opf" media-type="application/oebps-package+xml"/>
</rootfiles></container>`,
      ],
      ['book.opf', content],
      ['cover.jpg', cover],
      ['nav.xhtml', page(`<nav epub:type="toc"><ol>${links}</ol></nav>`)],
      ...numbers.map((n): [string, string] => [
        `c${n}.xhtml`,
        page(`<h1>${name(n)}</h1>${n === 1 ? text : '<p>…</p>'}`),
      ]),
    ]),
  };
}
