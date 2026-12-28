const { bulkcrawl } = require('@bulkgrid/bulkcrawl');

async function main(urls) {
  if (!urls.length) throw Error('Provide at least one HTTP or HTTPS URL');
  const client = new bulkcrawl();
  try {
    const pages = client.crawlMany(urls, {
      stream: true, concurrency: 4, useHttp: true, httpOnly: true, formats: ['markdown']
    });
    for await (const page of pages) {
      if (!page.success) {
        console.error(page.url, page.error.message);
        process.exitCode = 1;
        continue;
      }
      console.log(JSON.stringify({ url: page.url, markdown: page.data.markdown.content }));
    }
  } finally {
    await client.close();
  }
}

main(process.argv.slice(2)).catch(error => {
  console.error(error);
  process.exitCode = 1;
});
