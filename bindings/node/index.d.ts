export * from './api';
import type { Format, Page, RestCrawlResult } from './api';
/** Callback-scoped Chromium adapter; commands reject once the hook completes. */
export interface HookBrowser { backend: 'chromiumoxide'; version(): string }
export interface HookCookie { name: string; value: string; domain: string; path: string; expires: number; httpOnly: boolean; secure: boolean; sameSite: 'Strict'|'Lax'|'None'; partitionKey?: string; _crHasCrossSiteAncestor?: boolean }
export interface HookContext { id: string; cookies(urls?: string|string[]): Promise<HookCookie[]>; addCookies(cookies: Array<Partial<HookCookie> & {name:string;value:string;url?:string}>): Promise<void>; clearCookies(options?: {name?: string|RegExp;domain?: string|RegExp;path?: string|RegExp}): Promise<void>; addInitScript(expression: string | ((arg: any) => unknown), arg?: unknown): Promise<void>; browser(): HookBrowser }
export interface HookLocator {
  nth(index: number): HookLocator;
  first(): HookLocator;
  last(): HookLocator;
  count(): Promise<number>;
  allTextContents(): Promise<string[]>;
  textContent(): Promise<string | null>;
  innerText(): Promise<string>;
  getAttribute(name: string): Promise<string | null>;
  isVisible(): Promise<boolean>;
  waitFor(options?: {state?: 'attached'|'detached'|'visible'|'hidden'; timeout?: number}): Promise<void>;
  click(): Promise<void>;
  fill(text: string): Promise<void>;
}
export interface HookPage {
  locator(selector: string): HookLocator;
  context(): HookContext;
  setExtraHTTPHeaders(headers: Record<string,string>): Promise<void>;
  setViewportSize(viewportSize: {width:number;height:number}): Promise<void>;
  addInitScript(expression: string | ((arg:any)=>unknown), arg?:unknown): Promise<void>;
  goto(url: string, options?: {waitUntil?: 'commit'|'domcontentloaded'|'load'|'networkidle'; timeout?: number}): Promise<{url(): string; status(): number; ok(): boolean; headers(): Record<string,string>} | null>;
  waitForFunction(expression: string | ((arg: any) => unknown), arg?: unknown, options?: {timeout?: number; polling?: number | 'raf'}): Promise<void>;
  click(selector: string): Promise<void>;
  fill(selector: string, text: string): Promise<void>;
  waitForSelector(selector: string, options?: { state?: 'attached' | 'detached' | 'visible' | 'hidden'; timeout?: number }): Promise<void>;
  waitForTimeout(milliseconds: number): Promise<void>;
  title(): Promise<string>;
  textContent(selector: string): Promise<string | null>;
  innerText(selector: string): Promise<string>;
  getAttribute(selector: string, name: string): Promise<string | null>;
  content(): Promise<string>;
  url(): Promise<string | null>;
  evaluate<T = unknown>(expression: string | ((arg: any) => T | Promise<T>), arg?: unknown): Promise<T>;
  keyboard: { press(key: string): Promise<void> };
  mouse: { wheel(x: number, y: number): Promise<void> };
}
export interface HookPayload {
  url?: string;
  page?: HookPage;
  /** Validated edits apply at supported execution/navigation/retrieval/result hook stages. */
  options?: CrawlOptions;
  browser?: HookBrowser;
  context?: HookContext | null;
  response?: { url: string; status: number; headers: Record<string, string> };
  result?: { content: string; status?: number; headers: Record<string, string>; contentType?: string; redirectedUrl?: string; networkRequests?: unknown[]; consoleMessages?: unknown[] };
  error?: Error;
}
export type HookName = 'onBrowserCreated' | 'onContextCreated' | 'onPageCreated' | 'onExecutionStarted' | 'beforeGoto' | 'afterGoto' | 'beforeRetrieveHtml' | 'beforeReturnResult' | 'onExecutionEnded' | 'onError';
export type WebCrawlerHooks = Partial<Record<HookName, (payload: HookPayload) => void | Promise<void>>>;

/** Ordered browser actions; require useHttp:false and useInteractions:true. */
export interface CrawlAction {
  type: 'click' | 'type' | 'wait' | 'scroll' | 'press' | 'screenshot' | 'evaluate';
  selector?: string;
  text?: string;
  key?: string;
  milliseconds?: number;
  x?: number;
  y?: number;
  /** Bulkcrawl extension: JavaScript expression, awaited before the next action. */
  expression?: string;
}

export interface WebCrawlerProxy { server: string; username?: string; password?: string; }

export interface ExtractionRunArgs { url:string; sections:string[]; chunks?:Array<Record<string,unknown>>; metadata?:Record<string,unknown>|null; }
export interface ExtractionRunResult { blocks:Array<{index:number;content:string;[key:string]:unknown}>; summary?:Record<string,unknown>|null; raw?:unknown; }
export type JsonExtractionFieldType = 'text'|'attribute'|'html'|'regex'|'nested'|'list'|'nested_list'|'computed';
export interface JsonExtractionField {
  name:string; type:JsonExtractionFieldType; selector?:string; attribute?:string;
  pattern?:string; flags?:string; fields?:JsonExtractionField[]; default?:unknown;
  transform?:'lowercase'|'uppercase'|'strip'; expression?:string;
}
export interface JsonExtractionSchema { name?:string; baseSelector:string; baseFields?:JsonExtractionField[]; fields:JsonExtractionField[]; }
export interface ExtractionConfig {
  strategy?: {name:string;inputFormat?:'markdown'|'cleanHtml'|'rawHtml'|'compactMarkdown'|'chunk';run:(args:ExtractionRunArgs)=>ExtractionRunResult|Promise<ExtractionRunResult>}
    | {preset:'noop'} | {preset:'regex';patterns:Record<string,string>;flags?:string;inputFormat?:string}
    | {preset:'cosine';inputFormat?:string;semanticFilter?:string;topK?:number;wordCountThreshold?:number;minSimilarity?:number;embeddingModel?:string}
    | {preset:'llm';mode?:'blocks'|'schema';schema?:Record<string,unknown>;inputFormat?:string;prompt?:string;instruction?:string;model?:string;temperature?:number;maxSections?:number;joinSeparator?:string;chunkTokenThreshold?:number;overlapRate?:number;wordTokenRate?:number;forceJson?:boolean}
    | {preset:'tables-llm';includeCaptions?:boolean;inputFormat?:string;model?:string;temperature?:number;maxTables?:number;maxRowsPerTable?:number;prompt?:string}
    | {preset:'tables';includeCaptions?:boolean;inputFormat?:string}
    | {preset:'json-css'|'json-xpath';schema:JsonExtractionSchema;inputFormat?:'markdown'|'cleanHtml'|'rawHtml'|'compactMarkdown'|'chunk'};
  forceExtraction?:boolean;
}
export interface CrawlOptions {
  networkPolicy?: 'local' | 'public';
  respectRobotsTxt?: boolean;
  crawlDelayMs?: number;
  /** Randomized per-domain pacing range in milliseconds (defaults 100–400). */
  pacingMinMs?: number;
  pacingMaxMs?: number;
  /** Omit for one automatic retry on eligible blocks; true starts stealth; false disables it. */
  stealth?: boolean;
  markdown?: {strategy?: {preset: 'default';source?: 'rawHtml'|'cleanHtml'|'compactHtml'}};
  userQuery?: string;
  filter?: {strategy?: 'none'|'bm25'|'prune'|'llm'; bm25?: Record<string,unknown>; minWordThreshold?:number; pruneThreshold?:number; pruneThresholdType?:'fixed'|'dynamic'};
  extraction?: ExtractionConfig;
  chunking?: { options?: {type:'identity'|'sentence'} | {type:'regex'; patterns?:string[]} | {type:'fixedWord'; chunkSize?:number} | {type:'slidingWindow'; windowSize?:number; step?:number} | {type:'overlappingWindow'; windowSize?:number; overlap?:number}; target?:'markdown'|'cleanHtml'|'rawHtml'; estimator?:(text:string)=>number; };
  abortSignal?: AbortSignal;
  hooks?: WebCrawlerHooks;
  headers?: Record<string, string>;
  userAgent?: string;
  location?: {country?:string;languages?:string[];timezone?:string};
  useHttp?: boolean;
  useLlmsTxt?: boolean;
  httpOnly?: boolean;
  deferChallengeToProxy?: boolean;
  proxy?: WebCrawlerProxy;
  formats?: ('rawHtml' | 'cleanHtml' | 'markdown' | 'links' | 'text')[];
  timeout?: number;
  waitAfterLoad?: number;
  waitForSelector?: string;
  waitUntil?: 'load' | 'domcontentloaded' | 'commit' | 'networkidle';
  waitForImages?: boolean;
  removeConsentPopups?: boolean;
  removeOverlayElements?: boolean;
  processIframes?: boolean;
  blockAds?: boolean;
  blockMedia?: boolean;
  bodyVisibilityBehavior?: 'warn'|'error';
  cssSelector?: string;
  useInteractions?: boolean;
  screenshot?: 'screenshot' | 'fullPageScreenshot';
  pdf?: boolean;
  captureMhtml?: boolean;
  captureNetworkRequests?: boolean;
  captureConsoleMessages?: boolean;
  fetchSslCertificate?: boolean;
  managedBrowser?: {enabled?:boolean;userDataDir?:string;debuggingPort?:number;cdpUrl?:string;headless?:boolean;host?:string;extraArgs?:string[]};
  virtualScroll?: {containerSelector: string; scrollCount?: number; scrollBy?: 'container_height' | 'page_height' | number; waitAfterScroll?: number;};
  actions?: CrawlAction[];
  includeTags?: string[];
  excludeTags?: string[];
}

/** Deep traversal with callback scoring; with optional discovery seeding. */
export interface URLScorer { score(url: string): number; }
export interface DeepCrawlOptions {
  seedOptions?: SeedDomainOptions;
  urlScorers?: URLScorer[];
  maxDepth: number;
  maxPages?: number;
  includeExternal?: boolean;
  includeDocumentLinks?: boolean;
  restrictToStartPath?: boolean;
  includePaths?: string[];
  excludePaths?: string[];
  scoreThreshold?: number;
  normalizeScores?: boolean;
  crawlOptions?: CrawlOptions & { concurrency?: number };
}

/** Supported HTTP subset; HTTP proxy endpoints are supported. */
export interface FetchTextOptions {
  networkPolicy?: 'local' | 'public';
  proxy?: WebCrawlerProxy;
  timeoutMs?: number;
  headers?: Record<string, string>;
  userAgent?: string;
  location?: {country?:string;languages?:string[];timezone?:string};
  accept?: string;
  followRedirects?: boolean;
  method?: 'GET' | 'HEAD';
  abortSignal?: AbortSignal;
  maxResponseBytes?: number;
  publicOnly?: boolean;
  decompressGzip?: boolean;
}

export interface FetchTextResult {
  content: string;
  contentType: string | null;
  headers: Record<string, string>;
  status: number;
  finalUrl?: string;
  responseTimeMs: number;
}
export function fetchTextContent(url: string, options?: FetchTextOptions): Promise<FetchTextResult>;

export interface CrawlResult {
  url: string;
  success: boolean;
  data: {
    skipReason?: 'unsupported_file_type' | 'unsupported_archive';
    pdfBase64?: string;
    fileBase64?: string;
    fileMimeType?: string;
    mhtmlBase64?: string;
    extractedContent?: ExtractionRunResult;
    extractStartedAt?: string;
    extractCompletedAt?: string;
    extractTimeMs?: number;
    chunking?: {options: NonNullable<CrawlOptions['chunking']>['options']; target:string};
    chunks?: Array<{id:string;content:string;startIndex:number;endIndex:number;wordCount:number;tokenEstimate:number}>;
    screenshot?: { data: string; format: 'jpeg' | 'png'; width: number; height: number };
    rawHtml?: { content: string; wordCount: number; contentLength: number };
    cleanHtml?: { content: string; wordCount: number; contentLength: number };
    text?: { content: string; wordCount: number; contentLength: number };
    compactHtml?: string;
    compactMarkdown?: { content: string; wordCount: number; contentLength: number };
    markdown?: { content: string; wordCount: number; contentLength: number };
    metadata?: Record<string, unknown>;
    links?: { href: string; rel: string[]; text?: string; title?: string; domain: string }[];
    accessBlock?: CrawlAccessBlockSignal;
    responseHeaders?: Record<string, string>;
    redirectedUrl: string;
    status: number;
    responseTimeMs: number;
    fetchMode: 'browser' | 'http';
  } | null;
  error?: { code: 'CRAWL_ERROR' | 'CRAWL_HTTP_ERROR' | 'CRAWL_BLOCKED'; message: string; statusCode?: number };
}

export interface CrawlAccessBlockSignal {
  isBlocked: boolean;
  provider: 'vercel' | 'unknown';
  reason: 'status_code' | 'challenge_page' | 'status_and_challenge';
  statusCode?: number | null;
  matchedSignals: string[];
}
export function isBrowserChallenge(block?: CrawlAccessBlockSignal | null): boolean;
/** Raised when memory admission exceeds its configured wait timeout. */
export class CrawlMemoryPressureError extends Error {
  constructor(waitSeconds: number);
}

export interface MapOptions {
  networkPolicy?: 'local' | 'public';
  limit?: number;
  search?: string;
  ignoreQueryParameters?: boolean;
  includeSubdomains?: boolean;
  timeout?: number;
}

export type MapExecutionOptions = MapOptions & { abortSignal?: AbortSignal };
export interface MapLink {
  url: string;
  title?: string;
  description?: string;
}
export interface MapResult {
  success: true;
  links: MapLink[];
  warnings?: string[];
}

export interface NormalizeUrlOptions {
  base?: string;
  dropHash?: boolean;
  lowercaseHost?: boolean;
  stripTrailingSlash?: boolean;
  trackingParams?: string[];
  trackingParamPrefixes?: string[];
}
export interface NormalizeIdentityUrlOptions {
  base?: string;
}
export function normalizeUrl(input: string, options?: NormalizeUrlOptions): string | null;
export function normalizeIdentityUrl(input: string, options?: NormalizeIdentityUrlOptions): string | null;
export function getQuerylessUrl(input: string): string | null;
export function isCrawlableContentUrl(input: string, base?: string): boolean;
export function generateContentHash(content: string): string;

export type BatchOptions = CrawlOptions & { concurrency?: number; abortSignal?: AbortSignal };

export interface SmartCrawlOptions {
  query: string; strategy?: 'lexical'|'embedding';
  embedding?: {model?:string;nQueryVariations?:number;minConfidenceThreshold?:number;validationMinScore?:number;qualityMin?:number;qualityMax?:number;qualityScale?:number;duplicateSimilarityThreshold?:number;coverageTau?:number};
  crawl?: { maxDepth?: number; maxPages?: number; topKLinks?: number;
    minGainThreshold?: number; confidenceThreshold?: number; crawlOptions?: BatchOptions; };
  filters?: { includeExternal?: boolean; allowedDomains?: string[]; excludedPatterns?: string[]; };
  semantic?: { saturationThreshold?: number; consistencyThreshold?: number;
    coverageWeight?: number; consistencyWeight?: number; saturationWeight?: number; alphaShapeAlpha?: number; };
  persistence?: { resumeFrom?: string; saveStatePath?: string; initializeRepositoryService?: boolean; };
}
export interface SeedDomainOptions {
  networkPolicy?: 'local' | 'public';
  maxUrls?: number; pattern?: string; filterNonsenseUrls?: boolean;
  includePaths?: string[]; excludePaths?: string[];
  sources?: Array<'sitemap' | 'llms_txt' | 'cc'>;
  liveCheck?: boolean; respectRobots?: boolean; userAgent?: string;
  requestTimeoutMs?: number; concurrency?: number; hitsPerSec?: number;
  extractHead?: boolean; query?: string; scoreThreshold?: number;
  bm25UseStemming?: boolean; ccForce?: boolean;
  restrictToStartPath?: boolean; pathScope?: string;
}
export interface HeadData {
  title?: string; charset?: string; lang?: string;
  meta: Record<string, string>;
  link: Record<string, Array<{href?: string; as?: string; type?: string; hreflang?: string}>>;
  jsonld: unknown[];
}
export interface UrlSeed { url: string; status: 'unknown' | 'valid' | 'not_valid'; headData?: HeadData; relevanceScore?: number; }
export interface SeedDomainResult { seeds: UrlSeed[]; stats: {
  sitemapCandidates: number; sitemapCandidatesMissing: number;
  sitemapExpanded: number; sitemapFetchFailures: number; ccAttempted: boolean;
  ccAdded: number; totalDiscovered: number;
}; }
export function closeProxyDispatchers(): Promise<void>;
export interface CrawlServiceConfig {
  networkPolicy?: 'local' | 'public';
  respectRobotsTxt?: boolean;
  crawlDelayMs?: number;
  /** Randomized per-domain pacing range in milliseconds (defaults 100–400). */
  pacingMinMs?: number;
  pacingMaxMs?: number;
  /** Default browser mode; individual crawl options can override it. */
  stealth?: boolean;
  markdown?: {strategy?: {preset: 'default';source?: 'rawHtml'|'cleanHtml'|'compactHtml'}};
  extraction?: ExtractionConfig;
  chunking?: CrawlOptions['chunking'];
  timeout?: number; userAgent?: string; proxy?: WebCrawlerProxy;
  orchestrator?: { memory?: { memoryThresholdPercent?: number; criticalThresholdPercent?: number; recoveryThresholdPercent?: number; checkInterval?: number; maxSessionPermit?: number; fairnessTimeout?: number; memoryWaitTimeout?: number | null; } };
  webCrawler?: CrawlOptions & { headless?: true; chromeChannel?: 'chrome' };
}
export type RemoteOptions =
  | { apiUrl: string; apiKey?: string; mode?: 'server'; timeoutMs?: number }
  | { apiKey: string; apiUrl?: string; mode?: 'cloud'; timeoutMs?: number }
  | { mode: 'cloud' | 'server'; apiUrl?: never; apiKey?: string; timeoutMs?: number };
export interface ScrapeOptions {
  /** Native only. Disable browser fallback, including on JavaScript challenges. */
  httpOnly?: boolean;
  /** Native only. */
  networkPolicy?: 'local' | 'public';
  formats?: Format[];
  timeout?: number;
  waitForSelector?: string;
  waitAfterLoad?: number;
  abortSignal?: AbortSignal;
}
/** @deprecated Use BulkCrawl. */
export { BulkCrawl as bulkcrawl };
export class BulkCrawl {
  close(): Promise<void>;
  constructor(config?: CrawlServiceConfig | RemoteOptions | string);
  scrape(url: string, options?: ScrapeOptions): Promise<Page>;
  crawl(url: string, options?: ScrapeOptions & { maxPages?: number; maxDepth?: number }): Promise<RestCrawlResult>;
  static fromConfigFile(path: string): BulkCrawl;
  smartCrawl(rootUrl: string, options: SmartCrawlOptions & { stream: true }): Promise<AsyncGenerator<CrawlResult, void, unknown>>;
  smartCrawl(rootUrl: string, options: SmartCrawlOptions & { stream?: false }): Promise<CrawlResult[]>;
  seedUrls(domain: string, options?: SeedDomainOptions): Promise<UrlSeed[]>;
  seedUrlsWithStats(domain: string, options?: SeedDomainOptions): Promise<SeedDomainResult>;
  registerHook(name: HookName, handler: NonNullable<WebCrawlerHooks[HookName]>): () => void;
  registerHooks(hooks: WebCrawlerHooks): Array<() => void>;
  clearHooks(): void;
  getHookHandlers(name: HookName): Array<NonNullable<WebCrawlerHooks[HookName]>>;
  mergeHooks(...sources: Array<WebCrawlerHooks | undefined>): WebCrawlerHooks | undefined;
  crawlDeep(rootUrl: string, options: DeepCrawlOptions & { stream: true }): Promise<AsyncGenerator<CrawlResult, void, unknown>>;
  crawlDeep(rootUrl: string, options: DeepCrawlOptions & { stream?: false }): Promise<CrawlResult[]>;
  crawlMany(urls: string[], options: BatchOptions & { stream: true }): AsyncGenerator<CrawlResult, void, unknown>;
  crawlMany(urls: string[], options?: BatchOptions & { stream?: false }): Promise<CrawlResult[]>;
  map(url: string, options?: MapExecutionOptions): Promise<MapResult>;
  crawlUrl(url: string, options?: CrawlOptions): Promise<CrawlResult>;
}
export function matchesUrlPathFilters(url: string, includePaths?: string[], excludePaths?: string[]): boolean;
export function isUrlWithinCrawlScope(options: {
  url: string;
  rootUrl: string;
  includeExternal?: boolean;
  includePaths?: string[];
  excludePaths?: string[];
}): boolean;
export interface PathNode {
  path: string;
  depth: number;
  count: number;
  parent: string | null;
  name: string;
}
export interface LevelSummary {
  parent: string;
  total: number;
  shown: number;
}
export interface PathSummaryOptions {
  maxPerLevel?: number;
  minCount?: number;
}
export function summarizePathHierarchy(
  urls: string[],
  options?: PathSummaryOptions,
): {
  nodes: PathNode[];
  paths: PathNode[];
  levelSummaries: LevelSummary[];
};
export interface ConditionalRequestMeta {
  etag?: string | null;
  lastModified?: string | null;
}
export function buildConditionalHeaders(meta?: ConditionalRequestMeta): HeadersInit | undefined;
export function extractConditionalResponseMeta(res: Response): ConditionalRequestMeta;
