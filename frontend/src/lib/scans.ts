/** The pages of a document that are only images. */
export interface Scan {
  format: string;
  /** `unavailable` if the server cannot read images. */
  state: 'waiting' | 'done' | 'left' | 'language' | 'unavailable';
  /** Code of a language that the server cannot read. */
  missing: string | null;
  pages: number;
  read: number;
  failed: number;
  /** Some of them were read. */
  has_text: boolean;
  /** As Tesseract names them. */
  languages: string[];
}

/** What a library does with them. */
export interface ScansState {
  enabled: boolean;
  /** Null if the server cannot read images. */
  engine: { version: string; languages: string[] } | null;
  /** Documents that have such pages. */
  files: number;
  waiting: number;
  left: number;
  /** Of the documents that wait. */
  pages: { done: number; total: number };
  problems: {
    id: string;
    title: string;
    format: string;
    missing: string | null;
    failed: number;
  }[];
}

/** The names of texts that tell where the reading of a document is. */
export function scanTexts(scan: Scan): string[] {
  const texts: string[] = [];
  if (scan.state !== 'done' && !(scan.state === 'left' && scan.has_text)) {
    texts.push(`scan_${scan.state}`);
  }
  if (scan.has_text) texts.push('scan_recognised');
  if (scan.failed) texts.push('scan_failed');
  return texts;
}
