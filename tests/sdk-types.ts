import {
  bulkcrawl, SelfHosted, BulkcrawlCloud, BulkcrawlError,
  type CrawlResult, type RestCrawlResult, type MapResult, type RestMapResult,
} from '@bulkgrid/bulkcrawl';

async function check(url: string) {
  const crawler = new bulkcrawl();
  const local: CrawlResult = await crawler.crawlUrl(url);
  const links: MapResult = await crawler.map(url);
  await crawler.close();
  const server = new SelfHosted();
  const remote: RestCrawlResult = await server.crawl({url});
  const mapped: RestMapResult = await server.map({url});
  const run = await new BulkcrawlCloud().crawl({urls: [url]});
  return [local, links, remote, mapped, run.id, BulkcrawlError];
}
