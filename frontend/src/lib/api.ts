// Client of the API: keeps the token in localStorage and sends it, also to download
// covers and files as blobs.

import type { ConnectRequest, SignIn } from './connect';
import type { ApiToken, Right } from './tokens';
import type { Completion, CompletionState } from './completion';
import type { Book } from './books.svelte';
import type { Scan, ScansState } from './scans';
import type {
  Catalogue,
  Display,
  DocumentType,
  Library,
  Status,
  View,
  ViewSettings,
} from './browse.svelte';
import type { Opened } from './hidden.svelte';
import type { Frequency, Issue } from './issues';
import type { Role as Work, Roles } from './people';
import type { Destination, SearchResult } from './search';

export const TOKEN_KEY = 'rayonne_token';

export function getToken(): string | null {
  return localStorage.getItem(TOKEN_KEY);
}

export function setToken(token: string | null): void {
  if (token) localStorage.setItem(TOKEN_KEY, token);
  else localStorage.removeItem(TOKEN_KEY);
}

export interface ExportState {
  state: 'ready' | 'running' | 'done' | 'failed';
  books: number;
  total: number;
  bytes: number;
  missing_count: number;
  /** The first files that could not be read. */
  missing: string[];
  /** It stopped because the connection was too slow. */
  slow?: boolean;
  /** Left out: Calibre does not know them. */
  unknown_languages?: string[];
}

/** A language that documents can have. */
export interface Language {
  /** Three letters, as in Calibre. */
  code: string;
  en: string;
  fr: string;
  /** Its other codes and names. */
  also?: string[];
}

/** Lets someone choose a new password, once. */
export interface PasswordLink {
  link: string;
  /** How long it works. */
  hours: number;
  email_sent: boolean;
  /** The mail server refused it, or did not answer. */
  email_failed: boolean;
}

export interface SecondFactorSetup {
  secret: string;
  otpauth_url: string;
  qr_svg: string;
}

export interface McpSettings {
  enabled: boolean;
  /** Whether people can connect assistants by signing in, as the administrator chose. */
  sign_in: boolean;
  /** Whether it works. */
  sign_in_status: SignIn;
}

export class ApiError extends Error {
  status: number;
  /** What the interface translates. The message is for developers. */
  code?: string;
  /** Values for the translated text. */
  params?: Record<string, string | number>;
  constructor(status: number, message: string, code?: string, params?: ApiError['params']) {
    super(message);
    this.status = status;
    this.code = code;
    this.params = params;
  }
}

/** The server would answer the same again. It is not so when it only asks to wait. */
export const isFinal = (e: unknown): boolean =>
  e instanceof ApiError && e.status < 500 && e.status !== 429;

/** Why something was not done, as the server tells it. */
export interface Refused {
  error: string;
  code: string;
  params?: ApiError['params'];
}

/** How far a move of many books is. */
export interface ManyMoved {
  total: number;
  done: number;
  over: boolean;
  /** The server stopped before the end. */
  interrupted: boolean;
  /** Once it is over. */
  moved: string[];
  /** The first books that could not be moved. */
  stayed: { id: string; title: string | null; why: Refused }[];
  stayed_count: number;
  /** Why the others were not tried. */
  error: Refused | null;
}

/** What becomes of a list of names. */
export interface ListChange {
  add?: string[];
  remove?: string[];
  /** These ones, whatever there was. */
  replace?: string[];
}
/** The same for many books. What is absent does not change. */
export interface Together {
  type?: DocumentType;
  authors?: ListChange;
  roles?: Partial<Record<Work, ListChange>>;
  series?: string;
  /** The number of the first book. */
  number_from?: number;
  publisher?: string;
  pubdate?: string;
  languages?: ListChange;
  tags?: ListChange;
  /** By label. */
  custom?: Record<string, ListChange>;
  /** What loses its value: a property, a role, or a column as `#label`. */
  empty?: string[];
}
/** What several books have in common, by property. Columns are named `#label`. */
export interface SharedValues {
  total: number;
  /** Names in use, the most frequent ones first. */
  names: Record<string, { name: string; books: number }[]>;
  values: Record<string, { value?: string | null; several?: boolean }>;
  columns: CustomColumn[];
}
export interface ManyEdited {
  total: number;
  done: number;
  over: boolean;
  changed: number;
  interrupted: boolean;
  /** Why no book changed, and the one that prevented it. */
  error: Refused | null;
  error_book: string | null;
}

/** The error in an answer. A proxy may have written something else than JSON. */
export async function refusal(answer: Response): Promise<ApiError> {
  const data = await answer.json().catch(() => null);
  return new ApiError(answer.status, data?.error ?? answer.statusText, data?.code, data?.params);
}

/** Called with the part of a file that is sent, from 0 to 1. */
export type OnSent = (sent: number) => void;

/** Does as `fetch`, which does not tell how much of the body is sent. */
function post(
  address: string,
  headers: Record<string, string>,
  body: FormData,
  onSent: OnSent,
): Promise<Response> {
  return new Promise((done, failed) => {
    const call = new XMLHttpRequest();
    call.open('POST', address);
    for (const [name, value] of Object.entries(headers)) call.setRequestHeader(name, value);
    call.upload.onprogress = ({ lengthComputable, loaded, total }) => {
      if (lengthComputable && total) onSent(loaded / total);
    };
    call.upload.onload = () => onSent(1);
    call.onload = () => {
      const type = call.getResponseHeader('content-type');
      done(
        new Response(call.responseText || null, {
          status: call.status,
          statusText: call.statusText,
          headers: type ? { 'Content-Type': type } : {},
        }),
      );
    };
    call.onerror = call.onabort = () => failed(new TypeError('Failed to fetch'));
    call.send(body);
  });
}

/** The caller says what the server answers: it is not checked. */
async function request<T>(path: string, opts: RequestInit = {}, onSent?: OnSent): Promise<T> {
  const headers: Record<string, string> = { ...((opts.headers as Record<string, string>) ?? {}) };
  const token = getToken();
  if (token) headers['Authorization'] = `Bearer ${token}`;
  // The browser gives the Content-Type of a FormData, with its boundary.
  if (opts.body && !headers['Content-Type'] && !(opts.body instanceof FormData))
    headers['Content-Type'] = 'application/json';

  const res =
    onSent && opts.body instanceof FormData
      ? await post(`/api${path}`, headers, opts.body, onSent)
      : await fetch(`/api${path}`, { ...opts, headers });
  if (!res.ok) {
    // Someone else may have signed in since.
    if (res.status === 401 && getToken() === token) setToken(null);
    throw await refusal(res);
  }
  const ct = res.headers.get('content-type') ?? '';
  return ct.includes('application/json') ? res.json() : (res as T);
}

/** Downloads a cover or a file. */
export async function authBlob(path: string, signal?: AbortSignal): Promise<Blob> {
  const token = getToken();
  const headers: Record<string, string> = {};
  if (token) headers['Authorization'] = `Bearer ${token}`;
  const res = await fetch(`/api${path}`, { headers, signal });
  if (!res.ok) throw await refusal(res);
  return res.blob();
}

/** Offers a file to save. */
export function saveBlob(blob: Blob, name: string): void {
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = name;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 10000);
}

/** An image of a file of a document. */
export interface ImageInside {
  format: string;
  places: ('named' | 'first_page' | 'first_image')[];
  /** JPEG, in base64. */
  image: string;
}

/** The hidden libraries of someone, for this session. */
export interface HiddenState {
  /** How long they stay shown. */
  minutes: number;
  /** Before they hide again, or null. */
  seconds_left: number | null;
  /** Those that are shown now. */
  libraries: string[];
  /** What this page has open is hidden otherwise. */
  here?: boolean;
}

/** What a member may do in a library. */
export type Role = 'read' | 'read_write' | 'admin';

export interface User {
  id: string;
  email: string;
  /** Shown to other members with what the user shares. */
  name: string | null;
  is_global_admin: boolean;
  /** Names of the API tokens that stop working in a few days. */
  tokens_ending: string[];
}

export interface ReaderSettings {
  double_page: boolean;
  /** Pages go from right to left. Null for the direction of the type. */
  rtl: boolean | null;
}

/** What a rating is about: the book, or one of its files for `ebook`. */
export interface RatingTarget {
  criterion: 'overall' | 'writing' | 'content' | 'ebook';
  format?: string;
}

export interface Progress {
  done: number;
  total: number;
}

/** State of the search index of a library. */
export interface AuditEntry {
  id: number;
  at: string;
  actor: string | null;
  action: string;
  outcome: 'success' | 'refused' | 'failed';
  library: string | null;
  target_kind: string | null;
  target: string | null;
  details: Record<string, unknown>;
}

/** The last cleaning of the files of a library that someone started. */
export interface CleaningRun {
  started_by: string | null;
  started_at: string;
  ended_at: string | null;
  stopped: boolean;
  /** Nothing was changed. */
  simulation: boolean;
  files: number;
  waiting: number;
  cleaned: number;
  unchanged: number;
  kept: number;
  failed: number;
  given_up: number;
  saved: number;
}

export interface CleaningState {
  /** Files that were added, and wait without being asked for. */
  new: number;
  run: CleaningRun | null;
}

/** What was decided for a file, the last time that it was looked at. */
export interface CleanedFile {
  /** In the order in which files were looked at. */
  number: number;
  book_id: string;
  type: DocumentType;
  title: string;
  issue: Issue | null;
  format: string;
  at: string;
  result: string;
  detail: { difference: string; file: string } | null;
  decisions: CleaningDecision[];
  /** Decisions that were not sent. */
  hidden: number;
  /** Decisions that were not kept. */
  left_out: number;
}

export interface CleaningDecision {
  code: string;
  file: string;
  to?: string;
  /** Sizes in the archive. */
  before?: number;
  after?: number;
  /** The book that an EPUB file found inside became, or was already. */
  book?: string;
}

export interface IndexState {
  /** Null if the search by meaning is not set up. */
  model: string | null;
  /** Whether the text of the books is searched by meaning too. */
  passages: boolean;
  /** Why vectors cannot be computed at the moment. */
  error: string | null;
  books: Progress;
  texts: Progress;
  vectors: Progress;
  /** Versions for reading, made from the files for Kindle, and the bytes they take. */
  copies: { files: number; size: number };
  failure_count: number;
  /**
   * Its text cannot be read, or the model refused a part of it. Without a format when the
   * vector of the whole book failed.
   */
  failures: { id: string; title: string; format: string | null; reason: 'text' | 'meaning' }[];
}

/** Parameters of a request about these libraries. There must be some: without
 * any, the server answers for all those of the user. */
function among(libraries: string[], query: [string, string][]): URLSearchParams {
  if (!libraries.length) throw new Error('no library');
  return new URLSearchParams([
    ...libraries.map((id): [string, string] => ['library', id]),
    ...query,
  ]);
}

/** Settled once the last position is saved: it changes the reading status of a book. */
let positionSaved: Promise<unknown> = Promise.resolve();

/** Metadata proposed for a book: only the fields that have a proposal. */
export interface Proposals {
  authors?: string[];
  /** Who did what in a comic. */
  roles?: Roles;
  comments?: string;
  /** Those to add. */
  tags?: string[];
  series?: string;
  series_index?: number;
  publisher?: string;
  pubdate?: string;
  languages?: string[];
  isbn?: string;
}

/** What a source answered about a book. */
export interface Answer {
  /** The book that a public source found. */
  matched: { by_isbn: boolean; title: string; authors: string[]; url: string | null } | null;
  cover: string | null;
  proposals: Proposals;
  /** Code of what went wrong, instead of the rest. Only in answers that were kept. */
  error?: string;
}

/** Books that sources are asked about in the background. */
export interface Batch {
  id: string;
  started_by: string | null;
  created_at: string;
  sources: string[];
  model: string | null;
  books: number;
  waiting: number;
  ready: number;
  failed: number;
  nothing: number;
  stopped: boolean;
  /** Code of the reason why it waits. */
  problem: string | null;
  tokens: number;
  dollars: number | null;
}

/** What to ask about which books. */
export interface BatchRequest {
  sources: string[];
  language: string;
  lacking?: string;
  books?: string[];
}

export interface BatchEstimate {
  books: number;
  /** Left out, since they already wait for an answer or a review. */
  queued: number;
  max: number;
  cost: {
    model: string;
    tokens: number;
    dollars: number | null;
    measured: boolean;
    /** What the monthly limits still allow, if there are any. */
    left: number | null;
  } | null;
  /** For a source with a limit: comics that it can be asked about, and how many a day. */
  comics: { books: number; in_a_day: number } | null;
}

export type NameField = 'authors' | 'series' | 'publishers' | 'tags';
export type SameNames = { name: string; books: number }[];

/** Why a book is recommended: one that the user rated, and what links both. */
interface Reasoned {
  title: string;
  authors: string[];
  series: string | null;
  reason:
    | { kind: 'series' | 'author'; name: string }
    | { kind: 'tags'; names: string[] }
    | { kind: 'similar' };
  because: { id: string; title: string; rating: number };
}

export interface Suggestion extends Reasoned {
  id: string;
  type: DocumentType;
  issue: Issue | null;
  library_id: string;
  has_cover: boolean;
}

/** A book that no library of the user has. */
export interface AbsentBook extends Reasoned {
  source: string;
  source_id: string;
  cover: string | null;
  /** Its page in the source. */
  url: string | null;
  offers: Offer[];
}

/** A link to a site where a book can be looked for. */
export interface Offer {
  name: string;
  url: string;
}

/** Such a site: an address with blanks. */
export interface Shop {
  name: string;
  url: string;
  enabled: boolean;
  /** Codes. It goes first for the books in these languages. */
  languages: string[];
}

export interface AbsentSettings {
  /** Most absent books among those recommended, as a percentage. */
  share: number;
  /** For all books, those of the libraries too. */
  shops: Shop[];
  /** Those that can be added without typing their address. */
  known: Shop[];
  /** Who finds them, if anyone. */
  source: string | null;
}

export interface Suggestions {
  results: Suggestion[];
  absent: AbsentBook[];
  /** Whether asking sources would bring more absent books. */
  incomplete: boolean;
  /** Books that the user rated, and those that they liked. */
  rated: number;
  liked: number;
}

/** A member of a library. */
export interface Member {
  id: string;
  email: string;
  role: Role;
  can_download: boolean;
  active: boolean;
}

/** An account, as administrators see it. */
export interface Account {
  id: string;
  email: string;
  name: string | null;
  is_global_admin: boolean;
  active: boolean;
}

/** An invitation that nobody has accepted yet. */
export interface Invitation {
  id: string;
  email: string;
  is_global_admin: boolean;
  /** Null when it opens no library. */
  role: Role | null;
  can_download: boolean;
  /** Null when it opens none, or one that the caller has no access to. */
  library: string | null;
  invited_by: string | null;
  expires_at: string;
  /** Whether its author may still make it. Its link does not work otherwise. */
  works: boolean;
}

/** What is deleted with an account. */
export interface Deletion {
  /** `people` are the addresses of the others who have access. */
  libraries: { id: string; name: string; books: number; people: string[] }[];
  /** Names of those that stay, but whose other administrators are all deactivated. */
  unmanaged: string[];
  /** To send back, so that nothing else is deleted than what was shown. */
  confirmation: string;
}

/** Whether and how anyone can make an account. */
export interface RegistrationStatus {
  open: boolean;
  captcha_enabled: boolean;
  captcha_site_key: string | null;
}

export interface Registration {
  registration_mode: 'locked' | 'open';
  captcha_enabled: boolean;
  captcha_site_key: string | null;
  captcha_verify_url: string | null;
  captcha_secret_set: boolean;
  /** Without it, all the files are lost with the master key. */
  recovery_key_set?: boolean;
}

export interface Smtp {
  smtp_host: string | null;
  smtp_port: string | null;
  smtp_username: string | null;
  smtp_from: string | null;
  smtp_password_set: boolean;
}

export type Provider = 'anthropic' | 'openai';

export interface AiSettings {
  provider: Provider;
  ready: boolean;
  /** Of the model in use, in US dollars for a million tokens. */
  price: { input: number; output: number } | null;
  /** What computes the vectors of the search by meaning. */
  embeddings: 'local' | 'voyage' | null;
  /** In tokens for a month. Null is no limit. */
  limits: { user: number | null; server: number | null };
  used: number;
  voyage_key_set: boolean;
  voyage_model: string | null;
  anthropic_key_set: boolean;
  anthropic_model: string | null;
  openai_url: string | null;
  openai_key_set: boolean;
  openai_model: string | null;
}

export interface SourceSettings {
  open_library: boolean;
  /** National libraries of France, Germany and Spain. */
  bnf: boolean;
  dnb: boolean;
  bne: boolean;
  grand_comics: boolean;
  zdb: boolean;
  wikidata: boolean;
  grand_comics_token_set: boolean;
  /** Requests that it accepts, null if it is off. */
  grand_comics_quota: { most: number; hours: number; left: number } | null;
  google_books: boolean;
  google_books_key_set: boolean;
}

/** What an import from Calibre would do. */
export interface ImportReport {
  books: number;
  new_books: number;
  duplicate_books: number;
  trashed_books: number;
  distinct_authors: number;
  distinct_series: number;
  formats: number;
  custom_columns: number;
  duplicates: string[];
  /** Left out by the import. */
  unknown_languages?: string[];
}

export interface ImportOutcome {
  imported: number;
  skipped_duplicates: number;
  skipped_trashed: number;
  formats_stored: number;
  covers_stored: number;
  unknown_languages?: string[];
}

/** The report of an import, or the import that has started. */
export interface ImportAnswer {
  report?: ImportReport;
  import?: ImportView;
}

/** An import that goes on in the server, or the last one of a library. */
export interface ImportView {
  id: string;
  library_id: string;
  library: string;
  /** Of this user. */
  mine: boolean;
  source: 'server' | 'webdav' | 'nextcloud';
  address: string | null;
  folder: string;
  state: 'running' | 'needs_access' | 'done' | 'cancelled' | 'failed';
  stopping: boolean;
  /** Only asks again for the files that failed. */
  only_problems: boolean;
  /** Why it waits, or why it ended. */
  problem: string | null;
  resume_at: string | null;
  title: string | null;
  /** Totals are not known at first. */
  books: { done: number; total: number | null };
  bytes: { done: number; total: number | null };
  /** Once this can be told. */
  left_seconds: number | null;
  outcome: ImportOutcome;
  problems: number;
  /** The first ones, once it is over. A cover has no format. */
  files: { title: string; format: string | null; book_id: string | null; reason: string }[];
  /** Whether Nextcloud still has to delete its app password, or did not. */
  access: 'leaving' | 'left' | null;
}

/** A column that a library brought from Calibre. */
export interface CustomColumn {
  label: string;
  name: string;
  datatype: string;
  is_multiple: boolean;
  choices: string[] | null;
}

/** What can be asked for metadata. */
export interface Source {
  id: string;
  name: string;
  /** Who receives the questions. */
  server: string;
  /** Those of the books that it knows best. Empty for no preference. */
  languages: string[];
  /** It can give covers. */
  covers?: boolean;
}

/** A program that finds books in another catalogue, as everyone sees it. */
export interface SourceModule {
  id: string;
  name: string;
  attribution: { text: string; url: string | null } | null;
}

/** What it says of itself. */
export interface ModuleDescription {
  id: string;
  name: string;
  types: ('book' | 'comic')[];
  languages: string[];
  fields: string[];
  may_be_kept: boolean;
  seconds_between_requests: number;
  attribution: SourceModule['attribution'];
}

/** As the administrator set it up. */
export interface ModuleSetup {
  id: string;
  url: string;
  key_set: boolean;
  enabled: boolean;
  /** Whether new books are completed with it. */
  completes: boolean;
  description: ModuleDescription;
}

/** All that is known of a book. */
export interface BookRecord {
  id: string;
  library_id: string;
  library: string;
  type: DocumentType;
  title: string;
  title_sort: string | null;
  author_sort: string | null;
  authors: string[];
  roles: Roles;
  /** Of no use for books and comics. */
  issue: Issue;
  series: string | null;
  series_index: number;
  publisher: string | null;
  pubdate: string | null;
  isbn: string | null;
  comments: string | null;
  tags: string[];
  languages: string[];
  has_cover: boolean;
  /** Another cover can be brought back. */
  previous_cover: boolean;
  /** From 0 to 5, by halves. */
  calibre_rating: number | null;
  status: Status;
  /** The one that this person read last, which the book may no longer have. */
  last_format: string | null;
  can_write: boolean;
  /** Has the role of administrator in its library. */
  can_manage: boolean;
  can_download: boolean;
  formats: {
    format: string;
    size: number;
    name: string;
    /** Before the server made it smaller, if it did. */
    original_size: number | null;
    /** Why it can only be downloaded, for a format that the reader opens. */
    unreadable: 'protected' | 'failed' | null;
  }[];
  identifiers: { type: string; val: string }[];
  custom_columns: CustomColumn[];
  custom: { label: string; value: string }[];
  /** Those that can be asked about it. */
  sources: Source[];
  /** Sites where it can be looked for, the best one first. */
  offers: Offer[];
  /** Where its values come from, and those to check. */
  completion: Completion;
  /** Its pages that are only images, if it has some. */
  scan: Scan | null;
}

export interface Publication {
  name: string;
  frequency: Frequency | null;
  issn: string | null;
  issues: number;
}

export interface TrashedBook {
  id: string;
  type: DocumentType;
  issue: Issue | null;
  title: string;
  authors: string[];
  deleted_at: string;
}

export interface SimilarBook {
  id: string;
  type: DocumentType;
  issue: Issue | null;
  title: string;
  authors: string[];
  has_cover: boolean;
}

/** A place in a book: that of an EPUB, or a page and maybe an area of it. */
/** An article of a newspaper or a magazine. */
export interface Article {
  title: string;
  authors: string[];
  section: string | null;
  /** First page, in the file, from 1. */
  page: number | null;
}

export interface Chapter {
  title: string;
  /** From 0. */
  level: number;
  location: Destination['location'] | null;
}

export interface BookContents {
  chapters: { format: string; entries: Chapter[] }[];
  articles: Article[];
}

export interface Place {
  cfi?: string;
  page?: number;
  /** Height from the bottom of the page of a PDF, in points. */
  top?: number;
  /** Highlighted lines: left, top, width and height, as parts of the page. */
  rects?: [number, number, number, number][];
}

export interface Annotation {
  id: string;
  format: string;
  location: Place;
  excerpt: string | null;
  note: string | null;
  color: string;
  /** Only for those of the user. */
  shared?: boolean;
  /** Only for those of others. */
  user?: string | null;
}

export interface MyRating extends RatingTarget {
  rating: number;
  review: string | null;
  shared: boolean;
}

export interface Average extends RatingTarget {
  count: number;
  average: number;
}

export interface Review extends RatingTarget {
  user: string | null;
  rating: number;
  review: string | null;
}

export const api = {
  login(
    email: string,
    password: string,
    totpCode?: string,
  ): Promise<{ totp_required: true } | { totp_required?: undefined; token: string }> {
    return request('/auth/login', {
      method: 'POST',
      body: JSON.stringify({ email, password, totp_code: totpCode }),
    });
  },
  me(): Promise<User> {
    return request('/me');
  },
  updateMe(name: string): Promise<User> {
    return request('/me', { method: 'PATCH', body: JSON.stringify({ name }) });
  },
  secondFactor(): Promise<{ enabled: boolean; recovery_codes: number }> {
    return request('/auth/totp');
  },
  setUpSecondFactor(password: string): Promise<SecondFactorSetup> {
    return request('/auth/totp/setup', { method: 'POST', body: JSON.stringify({ password }) });
  },
  verifySecondFactor(code: string): Promise<{ recovery_codes: string[] }> {
    return request('/auth/totp/verify', { method: 'POST', body: JSON.stringify({ code }) });
  },
  disableSecondFactor(password: string): Promise<unknown> {
    return request('/auth/totp/disable', { method: 'POST', body: JSON.stringify({ password }) });
  },
  renewRecoveryCodes(password: string): Promise<{ recovery_codes: string[] }> {
    return request('/auth/totp/recovery-codes', {
      method: 'POST',
      body: JSON.stringify({ password }),
    });
  },
  tokens(): Promise<{ tokens: ApiToken[]; sign_in: SignIn }> {
    return request('/tokens');
  },
  /** Who the assistant is that opened the page with these values. */
  connectRequest(asked: Record<string, string>): Promise<ConnectRequest> {
    return request('/oauth/request', { method: 'POST', body: JSON.stringify(asked) });
  },
  /** Connects it, or refuses with null. Gives the address that takes the answer to it. */
  connectDecision(
    user: string,
    asked: Record<string, string>,
    given: { rights: Right[]; libraries: string[] | null; expires_at: string | null } | null,
  ): Promise<{ redirect: string }> {
    const body = JSON.stringify({ user, request: asked, given });
    return request('/oauth/decision', { method: 'POST', body });
  },
  createToken(choice: {
    name: string;
    rights: Right[];
    libraries: string[] | null;
    expires_at: string | null;
  }): Promise<{ id: string; name: string; token: string }> {
    return request('/tokens', { method: 'POST', body: JSON.stringify(choice) });
  },
  /** Keeps only these rights and libraries. */
  reduceToken(id: string, kept: { rights: Right[]; libraries?: string[] }): Promise<unknown> {
    return request(`/tokens/${id}`, { method: 'PATCH', body: JSON.stringify(kept) });
  },
  revokeToken(id: string): Promise<unknown> {
    return request(`/tokens/${id}`, { method: 'DELETE' });
  },
  logout(): Promise<unknown> {
    return request('/auth/logout', { method: 'POST' });
  },
  registrationStatus(): Promise<RegistrationStatus> {
    return request('/auth/registration');
  },
  register(payload: {
    email: string;
    name: string;
    password: string;
    captcha_token?: string;
  }): Promise<unknown> {
    return request('/auth/register', { method: 'POST', body: JSON.stringify(payload) });
  },
  libraries(): Promise<{ libraries: Library[]; server_paths: boolean }> {
    return request('/libraries');
  },
  catalogues(): Promise<{ catalogues: Catalogue[] }> {
    return request('/catalogues');
  },
  /** Replaces the catalogue `id`, or makes one. */
  saveCatalogue(name: string, libraries: string[], id?: string): Promise<{ id: string }> {
    return request(id ? `/catalogues/${id}` : '/catalogues', {
      method: id ? 'PUT' : 'POST',
      body: JSON.stringify({ name, libraries }),
    });
  },
  deleteCatalogue(id: string): Promise<unknown> {
    return request(`/catalogues/${id}`, { method: 'DELETE' });
  },
  display(): Promise<{ display: Display | null }> {
    return request('/me/display');
  },
  /** `display` is a Display, in JSON. Sent even if the page is being left. */
  saveDisplay(display: string): Promise<unknown> {
    return request('/me/display', { method: 'PUT', body: display, keepalive: true });
  },
  views(): Promise<{ views: View[] }> {
    return request('/views');
  },
  /** Replaces the view that has this name, if there is one. */
  saveView(name: string, settings: ViewSettings): Promise<unknown> {
    return request('/views', { method: 'POST', body: JSON.stringify({ name, settings }) });
  },
  deleteView(id: string): Promise<unknown> {
    return request(`/views/${id}`, { method: 'DELETE' });
  },
  createLibrary(name: string): Promise<Library> {
    return request('/libraries', { method: 'POST', body: JSON.stringify({ name }) });
  },
  members(libraryId: string): Promise<{ members: Member[] }> {
    return request(`/libraries/${libraryId}/members`);
  },
  adminUsers(): Promise<{ users: Account[] }> {
    return request('/admin/users');
  },
  /** What is absent does not change. */
  changeAccount(id: string, change: Partial<Omit<Account, 'id'>>): Promise<unknown> {
    return request(`/admin/users/${id}`, { method: 'PATCH', body: JSON.stringify(change) });
  },
  accountDeletion(id: string): Promise<Deletion> {
    return request(`/admin/users/${id}/deletion`);
  },
  deleteAccount(id: string, confirmation: string): Promise<unknown> {
    return request(`/admin/users/${id}`, {
      method: 'DELETE',
      body: JSON.stringify({ confirmation }),
    });
  },
  createInvitation(payload: {
    email: string;
    is_global_admin?: boolean;
    library_id?: string;
    role?: string;
    can_download?: boolean;
  }): Promise<{ accept_url: string; email_sent: boolean; email_failed: boolean }> {
    return request('/admin/invitations', {
      method: 'POST',
      body: JSON.stringify({ ...payload, base_url: window.location.origin }),
    });
  },
  waitingInvitations(): Promise<{ invitations: Invitation[] }> {
    return request('/admin/invitations');
  },
  cancelInvitation(id: string): Promise<unknown> {
    return request(`/admin/invitations/${id}`, { method: 'DELETE' });
  },
  getInvitation(token: string): Promise<{ valid: boolean; email?: string }> {
    return request(`/auth/invitations/${encodeURIComponent(token)}`);
  },
  givePasswordLink(account: string): Promise<PasswordLink> {
    const body = JSON.stringify({ base_url: window.location.origin });
    return request(`/admin/users/${account}/password-link`, { method: 'POST', body });
  },
  passwordLink(token: string): Promise<{ valid: boolean; email?: string }> {
    return request(`/auth/password-links/${encodeURIComponent(token)}`);
  },
  choosePassword(token: string, password: string): Promise<unknown> {
    return request('/auth/password', { method: 'POST', body: JSON.stringify({ token, password }) });
  },
  changePassword(password: string, new_password: string): Promise<unknown> {
    const body = JSON.stringify({ password, new_password });
    return request('/me/password', { method: 'POST', body });
  },
  /** What this page has open keeps its library shown. */
  openHidden(page: string, { book, library }: Opened): Promise<HiddenState> {
    const body = JSON.stringify({ page, book: book ?? null, library: library ?? null });
    return request('/me/hidden/open', { method: 'POST', body });
  },
  showHidden(password: string): Promise<HiddenState> {
    return request('/me/hidden/show', { method: 'POST', body: JSON.stringify({ password }) });
  },
  hideHidden(): Promise<HiddenState> {
    return request('/me/hidden/hide', { method: 'POST' });
  },
  setHiddenMinutes(minutes: number): Promise<HiddenState> {
    return request('/me/hidden', { method: 'PUT', body: JSON.stringify({ minutes }) });
  },
  /** For the account of this person only. */
  setHidden(library: string, isHidden: boolean): Promise<HiddenState> {
    return request(`/libraries/${library}/hidden`, { method: isHidden ? 'PUT' : 'DELETE' });
  },
  endOtherSessions(): Promise<unknown> {
    return request('/me/sessions/end', { method: 'POST' });
  },
  acceptInvitation(token: string, name: string, password: string): Promise<unknown> {
    return request('/auth/accept-invitation', {
      method: 'POST',
      body: JSON.stringify({ token, name, password }),
    });
  },
  adminGetRegistration(): Promise<Registration> {
    return request('/admin/settings');
  },
  adminSetRegistration(change: Record<string, string | boolean>): Promise<Registration> {
    return request('/admin/settings/registration', { method: 'PUT', body: JSON.stringify(change) });
  },
  adminGetSmtp(): Promise<Smtp> {
    return request('/admin/settings/smtp');
  },
  adminSetSmtp(payload: Record<string, string>): Promise<Smtp> {
    return request('/admin/settings/smtp', { method: 'PUT', body: JSON.stringify(payload) });
  },
  adminGetAi(): Promise<AiSettings> {
    return request('/admin/settings/ai');
  },
  adminGetAbsent(): Promise<AbsentSettings> {
    return request('/admin/settings/absent');
  },
  adminSetAbsent(change: Partial<AbsentSettings>): Promise<AbsentSettings> {
    return request('/admin/settings/absent', { method: 'PUT', body: JSON.stringify(change) });
  },
  /** Whether AI assistants can use the server. */
  adminGetMcp(): Promise<McpSettings> {
    return request('/admin/settings/mcp');
  },
  adminSetMcp(enabled: boolean, sign_in: boolean): Promise<McpSettings> {
    const body = JSON.stringify({ enabled, sign_in });
    return request('/admin/settings/mcp', { method: 'PUT', body });
  },
  adminGetSources(): Promise<SourceSettings> {
    return request('/admin/settings/sources');
  },
  adminSetSources(change: Record<string, unknown>): Promise<SourceSettings> {
    return request('/admin/settings/sources', { method: 'PUT', body: JSON.stringify(change) });
  },
  sourceModules(): Promise<{ modules: SourceModule[] }> {
    return request('/source-modules');
  },
  adminGetModules(): Promise<{ modules: ModuleSetup[] }> {
    return request('/admin/settings/modules');
  },
  adminTestModule(what: { url: string; key?: string; id?: string }): Promise<ModuleDescription> {
    return request('/admin/settings/modules/test', { method: 'POST', body: JSON.stringify(what) });
  },
  adminAddModule(what: Record<string, unknown>): Promise<{ modules: ModuleSetup[] }> {
    return request('/admin/settings/modules', { method: 'POST', body: JSON.stringify(what) });
  },
  adminChangeModule(
    id: string,
    change: Record<string, unknown>,
  ): Promise<{ modules: ModuleSetup[] }> {
    return request(`/admin/settings/modules/${id}`, {
      method: 'PATCH',
      body: JSON.stringify(change),
    });
  },
  adminRemoveModule(id: string): Promise<{ modules: ModuleSetup[] }> {
    return request(`/admin/settings/modules/${id}`, { method: 'DELETE' });
  },
  adminSetAi(change: Record<string, unknown>): Promise<AiSettings> {
    return request('/admin/settings/ai', { method: 'PUT', body: JSON.stringify(change) });
  },
  removeMember(libraryId: string, userId: string): Promise<unknown> {
    return request(`/libraries/${libraryId}/members/${userId}`, { method: 'DELETE' });
  },
  /** Shares a library with an existing account. */
  addMember(libraryId: string, email: string, role: Role, canDownload: boolean): Promise<unknown> {
    return request(`/libraries/${libraryId}/members`, {
      method: 'POST',
      body: JSON.stringify({ email, role, can_download: canDownload }),
    });
  },
  shareLibrary(
    libraryId: string,
    userId: string,
    role: Role,
    canDownload = false,
  ): Promise<unknown> {
    return request(`/libraries/${libraryId}/members`, {
      method: 'POST',
      body: JSON.stringify({ user_id: userId, role, can_download: canDownload }),
    });
  },
  uploadBook(
    libraryId: string,
    file: File,
    onSent?: OnSent,
  ): Promise<{ status: string; book_id: string; format: string; title?: string }> {
    const form = new FormData();
    form.append('file', file, file.name);
    return request(`/libraries/${libraryId}/books`, { method: 'POST', body: form }, onSent);
  },
  /** Gives a file to a book. The answer says what became of it. */
  addFormat(
    bookId: string,
    file: File,
    { replace, elsewhere }: { replace: boolean; elsewhere: boolean },
    onSent?: OnSent,
  ): Promise<{ status: 'added' | 'replaced' | 'unchanged'; format: string }> {
    const form = new FormData();
    form.append('file', file, file.name);
    const path = `/books/${bookId}/formats?replace=${replace}&elsewhere=${elsewhere}`;
    return request(path, { method: 'POST', body: form }, onSent);
  },
  importCalibre(libraryId: string, path: string, commit = false): Promise<ImportAnswer> {
    return request(`/libraries/${libraryId}/import`, {
      method: 'POST',
      body: JSON.stringify({ path, commit }),
    });
  },
  importCalibreWebdav(
    libraryId: string,
    webdav: { url: string; username: string; password: string; remote_path: string },
    commit = false,
  ): Promise<ImportAnswer> {
    return request(`/libraries/${libraryId}/import`, {
      method: 'POST',
      body: JSON.stringify({ webdav, commit }),
    });
  },
  importCalibreNextcloud(
    libraryId: string,
    nextcloud: { ticket: string; remote_path: string },
    commit = false,
  ): Promise<ImportAnswer> {
    return request(`/libraries/${libraryId}/import`, {
      method: 'POST',
      body: JSON.stringify({ nextcloud, commit }),
    });
  },
  lastImport(libraryId: string): Promise<{ import: ImportView | null }> {
    return request(`/libraries/${libraryId}/import`);
  },
  /** Those in progress, in all the libraries where the user can import. */
  imports(): Promise<{ imports: ImportView[] }> {
    return request('/imports');
  },
  /** Tries again at once, with a new access if the source needs it. */
  resumeImport(
    libraryId: string,
    access: { ticket?: string; username?: string; password?: string } = {},
  ): Promise<{ import: ImportView | null }> {
    return request(`/libraries/${libraryId}/import/resume`, {
      method: 'POST',
      body: JSON.stringify(access),
    });
  },
  stopImport(libraryId: string): Promise<{ import: ImportView | null }> {
    return request(`/libraries/${libraryId}/import/stop`, { method: 'POST', body: '{}' });
  },
  /** Gives the page of Nextcloud where the user agrees. */
  startNextcloud(libraryId: string, url: string): Promise<{ ticket: string; login: string }> {
    return request(`/libraries/${libraryId}/import/nextcloud`, {
      method: 'POST',
      body: JSON.stringify({ url }),
    });
  },
  nextcloudState(libraryId: string, ticket: string): Promise<{ granted: boolean }> {
    return request(`/libraries/${libraryId}/import/nextcloud/${ticket}`);
  },
  /** Gives the access up, and tells whether Nextcloud deleted its app password. */
  endNextcloud(libraryId: string, ticket: string): Promise<{ deleted: boolean }> {
    return request(`/libraries/${libraryId}/import/nextcloud/${ticket}`, { method: 'DELETE' });
  },
  /** Gives a link that downloads the library once. */
  exportCalibre(libraryId: string, withText: boolean): Promise<{ ticket: string; url: string }> {
    return request(`/libraries/${libraryId}/export?with_text=${withText}`, { method: 'POST' });
  },
  exportState(libraryId: string, ticket: string): Promise<ExportState> {
    return request(`/libraries/${libraryId}/export/${ticket}`);
  },
  async books(
    libraries: string[],
    query: [string, string][],
  ): Promise<{ books: Book[]; total: number; to_check: number }> {
    await positionSaved;
    return request(`/books?${among(libraries, query)}`);
  },
  async book(id: string): Promise<BookRecord> {
    await positionSaved;
    return request(`/books/${id}`);
  },
  /** Changes the given fields only; an empty value clears a field. */
  editBook(id: string, fields: Record<string, unknown>): Promise<unknown> {
    return request(`/books/${id}`, { method: 'PATCH', body: JSON.stringify(fields) });
  },
  scans(library: string): Promise<ScansState> {
    return request(`/libraries/${library}/scans`);
  },
  setScans(library: string, enabled: boolean): Promise<unknown> {
    return request(`/libraries/${library}/scans`, {
      method: 'PUT',
      body: JSON.stringify({ enabled }),
    });
  },
  /** Reads the scans among documents that are already there, chosen as for a completion. */
  startScans(
    library: string,
    filters: [string, string][],
    chosen: string[] | null,
    /** Those that were read too, by the same engine or by the second one. */
    again: { again?: boolean; second?: boolean },
  ): Promise<{ books: number }> {
    return request(`/libraries/${library}/scans?${new URLSearchParams(filters)}`, {
      method: 'POST',
      body: JSON.stringify({ books: chosen, ...again }),
    });
  },
  /** Has the version of a scanned PDF with text that can be selected made. */
  askScanCopy(book: string): Promise<Scan['copy']> {
    return request(`/books/${book}/formats/PDF/text`, { method: 'POST' });
  },
  stopScans(library: string): Promise<{ books: number }> {
    return request(`/libraries/${library}/scans/stop`, { method: 'POST' });
  },
  completion(library: string): Promise<CompletionState> {
    return request(`/libraries/${library}/completion`);
  },
  setCompletion(
    library: string,
    change: { enabled?: boolean; ai?: boolean; unknown?: boolean },
  ): Promise<unknown> {
    return request(`/libraries/${library}/completion`, {
      method: 'PUT',
      body: JSON.stringify(change),
    });
  },
  /** Completes books that are already there: those chosen, or all those of the filters. */
  startCompletion(
    library: string,
    filters: [string, string][],
    chosen: string[] | null,
  ): Promise<{ books: number }> {
    return request(`/libraries/${library}/completion?${new URLSearchParams(filters)}`, {
      method: 'POST',
      body: JSON.stringify(chosen ? { books: chosen } : {}),
    });
  },
  stopCompletion(library: string): Promise<{ books: number }> {
    return request(`/libraries/${library}/completion/stop`, { method: 'POST' });
  },
  undoRun(library: string, run: string): Promise<{ books: number }> {
    return request(`/libraries/${library}/completion/undo`, {
      method: 'POST',
      body: JSON.stringify({ run }),
    });
  },
  undoCompletion(id: string): Promise<unknown> {
    return request(`/books/${id}/completion/undo`, { method: 'POST' });
  },
  /** Says that these fields of a book are right, once these changes are made. */
  confirmBook(id: string, fields: string[], changes: Record<string, unknown>): Promise<unknown> {
    return request(`/books/${id}/confirm`, {
      method: 'POST',
      body: JSON.stringify(Object.keys(changes).length ? { fields, changes } : { fields }),
    });
  },
  confirmBooks(
    library: string,
    filters: [string, string][],
    chosen: string[] | null,
  ): Promise<{ books: number }> {
    return request(`/libraries/${library}/books/confirm?${new URLSearchParams(filters)}`, {
      method: 'POST',
      body: JSON.stringify(chosen ? { books: chosen } : {}),
    });
  },
  /** Without a choice, changes all those of the filters. */
  changeTypes(
    library: string,
    filters: [string, string][],
    type: DocumentType,
    chosen: string[] | null,
  ): Promise<{ changed: number }> {
    return request(`/libraries/${library}/books/type?${new URLSearchParams(filters)}`, {
      method: 'PUT',
      body: JSON.stringify({ type, ...(chosen && { books: chosen }) }),
    });
  },
  previousCover(id: string): Promise<unknown> {
    return request(`/books/${id}/cover/previous`, { method: 'POST' });
  },
  /** The images of its files that can be its cover. */
  coversInside(id: string): Promise<{ images: ImageInside[] }> {
    return request(`/books/${id}/covers`);
  },
  /** The image at an address, as a cover. Nothing is saved. */
  async coverAt(id: string, address: string): Promise<Blob> {
    const res = await request<Response>(`/books/${id}/covers/address`, {
      method: 'POST',
      body: JSON.stringify({ address }),
    });
    return res.blob();
  },
  replaceCover(id: string, jpeg: Blob): Promise<unknown> {
    return request(`/books/${id}/cover`, {
      method: 'PUT',
      body: jpeg,
      headers: { 'Content-Type': 'image/jpeg' },
    });
  },
  /** The books of the trash after those that are on screen, and whether there are others. */
  /** `next` is where the others start, if there are some: `after` for the next request. */
  trash(
    libraryId: string,
    after: string | null,
  ): Promise<{ books: TrashedBook[]; next: string | null }> {
    const query = after === null ? '' : `?${new URLSearchParams({ after })}`;
    return request(`/libraries/${libraryId}/trash${query}`);
  },
  trashBook(id: string): Promise<unknown> {
    return request(`/books/${id}/trash`, { method: 'POST' });
  },
  /** Refused with `move_access_lost` if people would lose the book, unless `confirm`. */
  moveBook(id: string, library: string, confirm: boolean): Promise<unknown> {
    return request(`/books/${id}/move`, {
      method: 'POST',
      body: JSON.stringify({ library, confirm }),
    });
  },
  /** Refused as for one book. The answer comes before the end: see `manyMoved`. */
  moveBooks(from: string, books: string[], library: string, confirm: boolean) {
    return request<{ id: string; total: number }>(`/libraries/${from}/books/move`, {
      method: 'POST',
      body: JSON.stringify({ books, library, confirm }),
    });
  },
  manyMoved(id: string): Promise<ManyMoved> {
    return request(`/moves/${id}`);
  },
  /** Puts books in the trash, or takes them out of it. Gives those that changed. */
  setTrashed(library: string, books: string[], trashed: boolean): Promise<{ books: string[] }> {
    return request(`/libraries/${library}/books/${trashed ? 'trash' : 'restore'}`, {
      method: 'POST',
      body: JSON.stringify({ books }),
    });
  },
  sharedValues(library: string, books: string[]): Promise<SharedValues> {
    return request(`/libraries/${library}/books/shared`, {
      method: 'POST',
      body: JSON.stringify({ books }),
    });
  },
  /** `books` in the order of their numbers. The answer comes before the end: see `edited`. */
  editTogether(library: string, books: string[], change: Together) {
    return request<{ id: string; total: number }>(`/libraries/${library}/books/edit`, {
      method: 'POST',
      body: JSON.stringify({ books, change }),
    });
  },
  edited(id: string): Promise<ManyEdited> {
    return request(`/edits/${id}`);
  },
  undoTogether(id: string): Promise<{ id: string; total: number }> {
    return request(`/edits/${id}/undo`, { method: 'POST' });
  },
  /** The identifiers of books, from one place of the list to another. */
  bookIds(
    library: string,
    query: [string, string][],
    offset: number,
    limit: number,
  ): Promise<{ books: string[]; total: number }> {
    const part = [...query, ['offset', `${offset}`], ['limit', `${limit}`]];
    return request(`/libraries/${library}/books/ids?${new URLSearchParams(part)}`);
  },
  /** Those of these books that the filters keep, in the order asked with them. */
  keptBooks(library: string, filters: [string, string][], books: string[]) {
    const path = `/libraries/${library}/books/ids?${new URLSearchParams(filters)}`;
    return request<{ books: string[] }>(path, { method: 'POST', body: JSON.stringify({ books }) });
  },
  restoreBook(id: string): Promise<unknown> {
    return request(`/books/${id}/restore`, { method: 'POST' });
  },
  /** Permanently deletes a book that is in the trash. */
  purgeBook(id: string): Promise<unknown> {
    return request(`/books/${id}`, { method: 'DELETE' });
  },
  suggestions(libraries: string[], field: string, q: string): Promise<{ values: string[] }> {
    const query = among(libraries, [
      ['field', field],
      ['q', q],
    ]);
    return request(`/suggestions?${query}`);
  },
  languages(): Promise<{ languages: Language[] }> {
    return request('/languages');
  },
  /** Newspapers and magazines of some libraries. */
  publications(libraries: string[]): Promise<{ publications: Publication[] }> {
    return request(`/publications?${among(libraries, [])}`);
  },
  /** Months when the documents of the filters were published. */
  periods(
    libraries: string[],
    query: [string, string][],
  ): Promise<{ months: { month: string; books: number }[] }> {
    return request(`/periods?${among(libraries, query)}`);
  },
  /** Number of pages of a comic (CBZ or CBR). */
  comicPages(id: string, format: string): Promise<{ pages: number }> {
    return request(`/books/${id}/formats/${format}/pages`);
  },
  readerSettings(id: string): Promise<{ settings: ReaderSettings | null; type: DocumentType }> {
    return request(`/books/${id}/reader-settings`);
  },
  saveReaderSettings(id: string, settings: ReaderSettings): Promise<unknown> {
    return request(`/books/${id}/reader-settings`, {
      method: 'PUT',
      body: JSON.stringify(settings),
    });
  },
  getPosition(id: string, format: string): Promise<{ position: Place | null }> {
    return request(`/books/${id}/position?format=${encodeURIComponent(format)}`);
  },
  /** `finished` tells that the reader has just reached the end. */
  putPosition(id: string, format: string, position: unknown, finished: boolean): Promise<unknown> {
    const saving = request(`/books/${id}/position`, {
      method: 'PUT',
      body: JSON.stringify({ format, position, finished }),
      // Lets the request finish when the page is being closed.
      keepalive: true,
    });
    positionSaved = saving.catch(() => {});
    return saving;
  },
  setStatus(id: string, status: Status): Promise<unknown> {
    return request(`/books/${id}/status`, { method: 'PUT', body: JSON.stringify({ status }) });
  },
  annotations(
    id: string,
    format?: string,
  ): Promise<{ annotations: Annotation[]; shared: Annotation[] }> {
    const qs = format ? `?format=${encodeURIComponent(format)}` : '';
    return request(`/books/${id}/annotations${qs}`);
  },
  createAnnotation(id: string, body: unknown): Promise<{ id: string }> {
    return request(`/books/${id}/annotations`, { method: 'POST', body: JSON.stringify(body) });
  },
  updateAnnotation(id: string, body: unknown): Promise<unknown> {
    return request(`/annotations/${id}`, { method: 'PUT', body: JSON.stringify(body) });
  },
  deleteAnnotation(id: string): Promise<unknown> {
    return request(`/annotations/${id}`, { method: 'DELETE' });
  },
  contents(id: string): Promise<BookContents> {
    return request(`/books/${id}/contents`);
  },
  /** Refused if others have taken the place of those that were `known`. */
  saveArticles(id: string, articles: Article[], known: Article[]): Promise<void> {
    return request(`/books/${id}/articles`, {
      method: 'PUT',
      body: JSON.stringify({ articles, known }),
    });
  },
  myAppreciations(id: string): Promise<{ appreciations: MyRating[] }> {
    return request(`/books/${id}/appreciation`);
  },
  setAppreciation(
    id: string,
    target: RatingTarget,
    value: { rating: number; review: string | null; shared: boolean },
  ): Promise<unknown> {
    return request(`/books/${id}/appreciation`, {
      method: 'PUT',
      body: JSON.stringify({ ...target, ...value }),
    });
  },
  deleteAppreciation(id: string, target: RatingTarget): Promise<unknown> {
    const qs = new URLSearchParams({ ...target }).toString();
    return request(`/books/${id}/appreciation?${qs}`, { method: 'DELETE' });
  },
  appreciations(id: string): Promise<{ averages: Average[]; reviews: Review[] }> {
    return request(`/books/${id}/appreciations`);
  },
  /** `meaning` is "failed" if only words could be searched. */
  search(
    libraries: string[],
    q: string,
    filters: [string, string][],
    limit: number,
  ): Promise<{ results: SearchResult[]; meaning: 'on' | 'off' | 'failed' }> {
    return request(`/search?${among(libraries, [...filters, ['q', q], ['limit', `${limit}`]])}`);
  },
  similar(id: string, limit = 8): Promise<{ results: SimilarBook[] }> {
    return request(`/books/${id}/similar?limit=${limit}`);
  },
  /** Books that the user may like, among all their libraries. */
  recommendations(): Promise<Suggestions> {
    return request('/recommendations');
  },
  /** Asks sources for absent books. Can take a minute. */
  findAbsent(): Promise<unknown> {
    return request('/recommendations/absent', { method: 'POST' });
  },
  dismissAbsent(book: AbsentBook): Promise<unknown> {
    const { source, source_id, title, authors, series } = book;
    return request(`/recommendations/absent/${source}/${source_id}/dismissal`, {
      method: 'PUT',
      body: JSON.stringify({ title, authors, series }),
    });
  },
  undismissAbsent({ source, source_id }: AbsentBook): Promise<unknown> {
    return request(`/recommendations/absent/${source}/${source_id}/dismissal`, {
      method: 'DELETE',
    });
  },
  /** Never recommends a book again. */
  dismiss(id: string): Promise<unknown> {
    return request(`/books/${id}/dismissal`, { method: 'PUT' });
  },
  undismiss(id: string): Promise<unknown> {
    return request(`/books/${id}/dismissal`, { method: 'DELETE' });
  },
  /** The audit log of a library, or all of it. Newest first. */
  audit(
    libraryId: string | undefined,
    filter: { before?: number; action?: string; outcome?: string; q?: string },
  ): Promise<{ entries: AuditEntry[]; more: boolean; retention_days: number }> {
    const query = new URLSearchParams();
    for (const [key, value] of Object.entries(filter)) if (value) query.set(key, String(value));
    return request(`${libraryId ? `/libraries/${libraryId}` : '/admin'}/audit?${query}`);
  },
  cleaning(libraryId: string): Promise<CleaningState> {
    return request(`/libraries/${libraryId}/cleaning`);
  },
  /** Cleans the files of some books, or of the whole library, or says what that would do. */
  startCleaning(
    libraryId: string,
    books?: string[],
    simulation = false,
  ): Promise<{ files: number }> {
    return request(`/libraries/${libraryId}/cleaning`, {
      method: 'POST',
      body: JSON.stringify({ books, simulation }),
    });
  },
  stopCleaning(libraryId: string): Promise<unknown> {
    return request(`/libraries/${libraryId}/cleaning/stop`, { method: 'POST' });
  },
  cleaningLog(
    libraryId: string,
    filter: {
      kind?: string;
      book?: string;
      before?: number;
      after?: number;
      whole?: boolean;
      simulation?: boolean;
    },
  ): Promise<{ files: CleanedFile[]; more: boolean }> {
    const query = new URLSearchParams();
    for (const [key, value] of Object.entries(filter)) if (value) query.set(key, String(value));
    return request(`/libraries/${libraryId}/cleaning/log?${query}`);
  },
  indexState(libraryId: string): Promise<IndexState> {
    return request(`/libraries/${libraryId}/index`);
  },
  /** Indexes the files that failed again, or the whole library. */
  indexLibrary(libraryId: string, all: boolean): Promise<unknown> {
    return request(`/libraries/${libraryId}/index`, {
      method: 'POST',
      body: JSON.stringify({ all }),
    });
  },
  estimateBatch(
    library: string,
    filters: [string, string][],
    batch: BatchRequest,
  ): Promise<BatchEstimate> {
    return request(`/libraries/${library}/batches/estimate?${new URLSearchParams(filters)}`, {
      method: 'POST',
      body: JSON.stringify(batch),
    });
  },
  startBatch(library: string, filters: [string, string][], batch: BatchRequest): Promise<unknown> {
    return request(`/libraries/${library}/batches?${new URLSearchParams(filters)}`, {
      method: 'POST',
      body: JSON.stringify(batch),
    });
  },
  /** The latest batches, how many books to review, and the sources that can be asked. */
  batches(library: string): Promise<{
    batches: Batch[];
    ready: number;
    sources: Source[];
  }> {
    return request(`/libraries/${library}/batches`);
  },
  stopBatch(id: string): Promise<unknown> {
    return request(`/batches/${id}/stop`, { method: 'POST' });
  },
  retryBatch(id: string): Promise<unknown> {
    return request(`/batches/${id}/retry`, { method: 'POST' });
  },
  discardBatch(id: string): Promise<unknown> {
    return request(`/batches/${id}`, { method: 'DELETE' });
  },
  /** Books with proposals of a batch to review. */
  reviewQueue(library: string): Promise<{ books: { id: string; title: string }[] }> {
    return request(`/libraries/${library}/review`);
  },
  keptProposals(id: string): Promise<{ model: string | null; answers: Record<string, Answer> }> {
    return request(`/books/${id}/proposals`);
  },
  reviewed(id: string): Promise<unknown> {
    return request(`/books/${id}/proposals`, { method: 'DELETE' });
  },
  duplicates(library: string): Promise<Record<NameField, { total: number; groups: SameNames[] }>> {
    return request(`/libraries/${library}/names/duplicates`);
  },
  mergeNames(
    library: string,
    field: NameField,
    names: string[],
    into: string,
  ): Promise<{
    books: number;
    /** Those that the library does not have. */
    unknown: string[];
  }> {
    return request(`/libraries/${library}/names/merge`, {
      method: 'POST',
      body: JSON.stringify({ field, names, into }),
    });
  },
  /** These names are not the same, though they look alike. */
  distinctNames(library: string, field: NameField, names: string[]): Promise<unknown> {
    return request(`/libraries/${library}/names/distinct`, {
      method: 'POST',
      body: JSON.stringify({ field, names }),
    });
  },
  /** Asks a source, which can take a minute. Nothing is saved. */
  proposals(id: string, source: string, language: string): Promise<Answer> {
    return request(`/books/${id}/proposals`, {
      method: 'POST',
      body: JSON.stringify({ source, language }),
    });
  },
};
