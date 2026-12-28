export interface ClientOptions {
  apiKey?: string;
  baseUrl?: string;
  timeoutMs?: number;
}
export interface RequestOptions {
  signal?: AbortSignal;
}
export type Format = 'markdown' | 'text' | 'cleanHtml' | 'rawHtml' | 'links';
export interface PageOptions {
  browser?: 'always' | 'never' | 'auto';
  formats?: Format[];
  stealth?: boolean;
  timeout?: number;
  waitForSelector?: string;
  waitAfterLoad?: number;
  languages?: string[];
  timezone?: string;
  respectRobotsTxt?: boolean;
  crawlDelayMs?: number;
  pacingMinMs?: number;
  pacingMaxMs?: number;
}
export interface ScrapeInput {
  url: string;
  options?: PageOptions;
}
export interface CrawlInput extends ScrapeInput {
  maxPages?: number;
  maxDepth?: number;
}
export interface MapInput {
  url: string;
  limit?: number;
  search?: string;
}
export interface FormatContent {
  content: string;
  wordCount: number;
  contentLength: number;
}
export interface Page {
  url: string;
  success: boolean;
  data:
    | (Partial<Record<'markdown' | 'text' | 'cleanHtml' | 'rawHtml', FormatContent>> & {
        status?: number | null;
        skipReason?: string;
        links?: Array<{
          href: string;
          rel: string[];
          domain: string;
          text?: string;
          title?: string;
        }>;
        redirectedUrl?: string;
        [key: string]: unknown;
      })
    | null;
  error?: { code: string; message: string; statusCode?: number };
}
export interface RestCrawlResult {
  success: boolean;
  pages: Page[];
  maxPages: number;
  maxDepth: number;
}
export interface RestMapResult {
  success: boolean;
  links: Array<{ url: string }>;
  warnings?: string[];
}
export class SelfHosted {
  constructor(options?: ClientOptions);
  health(options?: RequestOptions): Promise<{ status: 'ok' }>;
  scrape(input: ScrapeInput, options?: RequestOptions): Promise<Page>;
  crawl(input: CrawlInput, options?: RequestOptions): Promise<RestCrawlResult>;
  map(input: MapInput, options?: RequestOptions): Promise<RestMapResult>;
}
export type RunStatus = 'pending' | 'processing' | 'completed' | 'failed' | 'cancelled';
export interface Run {
  id: string;
  status: RunStatus;
  [key: string]: unknown;
}
export interface Results {
  results: Array<{ id: string; [key: string]: unknown }>;
  page: number;
  limit: number;
  total: number;
  [key: string]: unknown;
}
export interface CloudOptions {
  formats?: Format[];
  useHttp?: boolean;
  waitForSelector?: string;
  timeout?: number;
  waitAfterLoad?: number;
  [key: string]: unknown;
}
export interface CloudCrawlInput {
  urls: string[];
  options?: CloudOptions;
  config?: Record<string, unknown>;
  strategy?: 'lexical' | 'embedding';
}
export interface DeepCrawlInput {
  url: string;
  options?: CloudOptions;
  config?: { maxPages?: number; maxDepth?: number; [key: string]: unknown };
}
export interface CloudMapInput {
  url: string;
  config?: {
    limit?: number;
    search?: string;
    timeout?: number;
    includeSubdomains?: boolean;
    ignoreQueryParameters?: boolean;
  };
}
export interface ExtractInput {
  urls: string[];
  query: string;
  schema: Record<string, unknown>;
  maxRetries?: number;
}
export class BulkcrawlCloud {
  constructor(options?: ClientOptions);
  crawl(input: CloudCrawlInput, options?: RequestOptions): Promise<Run>;
  deepCrawl(input: DeepCrawlInput, options?: RequestOptions): Promise<Run>;
  map(input: CloudMapInput, options?: RequestOptions): Promise<Run>;
  extract(input: ExtractInput, options?: RequestOptions): Promise<Run>;
  getRun(runId: string, options?: RequestOptions): Promise<Run>;
  waitForRun(
    runId: string,
    options?: RequestOptions & { timeoutMs?: number; intervalMs?: number },
  ): Promise<Run>;
  listResults(
    runId: string,
    options?: RequestOptions & { page?: number; limit?: number },
  ): Promise<Results>;
  getResultContent(
    runId: string,
    resultId: string,
    options?: RequestOptions & { type?: Format },
  ): Promise<string>;
  cancelRun(runId: string, options?: RequestOptions): Promise<{ success: boolean }>;
}
export class BulkcrawlError extends Error {
  readonly code: string;
  readonly status?: number;
  readonly requestId?: string;
  readonly retryAfter?: string;
}
