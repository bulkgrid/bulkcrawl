import {
  BulkCrawl, SelfHosted, BulkcrawlCloud, BulkcrawlError,
  type CrawlResult, type RestCrawlResult, type MapResult, type RestMapResult,
} from '@bulkgrid/bulkcrawl';

async function check(url: string) {
  const crawler = new BulkCrawl();
  const remoteClient = new BulkCrawl({ apiUrl: url });
  const cloudClient = new BulkCrawl({ apiKey: 'fixture' });
  await crawler.seedUrls(url, { networkPolicy: 'public', sources: ['sitemap'] });
  await crawler.map(url, { networkPolicy: 'public' });
  await crawler.scrape(url, { httpOnly: true, networkPolicy: 'public' });
  await remoteClient.scrape(url);
  const completed: RestCrawlResult = await cloudClient.crawl(url, { maxPages: 2 });
  await Promise.all([remoteClient.close(), cloudClient.close()]);
  const local: CrawlResult = await crawler.crawlUrl(url);
  const links: MapResult = await crawler.map(url);
  await crawler.close();
  const server = new SelfHosted();
  const remote: RestCrawlResult = await server.crawl({url});
  const mapped: RestMapResult = await server.map({url});
  const run = await new BulkcrawlCloud().crawl({urls: [url]});
  return [local, links, remote, mapped, run.id, BulkcrawlError];
}
