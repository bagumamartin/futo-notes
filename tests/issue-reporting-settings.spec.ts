import { expect, type Page, test } from '@playwright/test';

const ISSUE_TRACKER_URL = 'https://github.com/futo-org/futo-notes/issues';

async function openSettings(page: Page): Promise<void> {
  await page.goto('/');
  await page.waitForLoadState('domcontentloaded');
  await page.locator('.sidebar-settings-btn').click();
  await expect(page.locator('.settings-title')).toBeVisible();
}

test('issue reporting exposes the shared copy and GitHub issue tracker link', async ({ page }) => {
  await page.addInitScript(() => {
    Object.defineProperty(window, 'open', {
      configurable: true,
      value: (url: string | URL | undefined) => {
        (
          window as typeof window & {
            __openedExternalUrl?: string;
          }
        ).__openedExternalUrl = String(url);
        return null;
      },
    });
  });

  await openSettings(page);

  await expect(page.getByRole('heading', { name: 'Issue Reporting' })).toBeVisible();
  await expect(page.getByText('Send crashes automatically', { exact: true })).toBeVisible();
  await expect(page.getByText('Crash Reporting', { exact: true })).toHaveCount(0);
  await expect(page.getByText('Always send automatically', { exact: true })).toHaveCount(0);

  await page.getByRole('button', { name: /Report an issue/ }).click();
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (
            window as typeof window & {
              __openedExternalUrl?: string;
            }
          ).__openedExternalUrl,
      ),
    )
    .toBe(ISSUE_TRACKER_URL);
});
