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
  /** Pages whose text is bad, whatever reads them. */
  poor: number;
  /** Pages that wait for the second engine, and whether the server has it. */
  again: number;
  can_again: boolean;
  /** The same PDF with text that can be selected. Null if there cannot be one. */
  copy: {
    state: 'none' | 'waiting' | 'ready' | 'refused';
    reason: 'signed' | 'protected' | 'failed' | null;
    size: number;
  } | null;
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
  /** The one that reads difficult pages again, and how many wait for it. Null without it. */
  second: { version: string; pages: number } | null;
  /** The PDFs with text made from them, and their size in storage. */
  copies: { files: number; size: number };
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
    poor: number;
  }[];
}

/** The names of texts that tell where the reading of a document is. */
export function scanTexts(scan: Scan): string[] {
  const texts: string[] = [];
  if (scan.state !== 'done' && !(scan.state === 'left' && scan.has_text)) {
    texts.push(`scan_${scan.state}`);
  }
  if (scan.has_text) texts.push('scan_recognised');
  if (scan.again && scan.state === 'done') texts.push('scan_second_waiting');
  if (scan.failed) texts.push('scan_failed');
  if (scan.poor) texts.push('scan_poor');
  return texts;
}
