import { test, expect } from "bun:test";
import { chromium } from "playwright";
import { createServer } from "vite";

test("admin session persists through reload and logs out", async () => {
    const external = process.env.BASE_URL;
    let connected = false;
    let authenticated = false;
    const session = crypto.randomUUID();

    const fixture = external
        ? undefined
        : Bun.serve({
              hostname: "127.0.0.1",
              port: 0,
              fetch: async (request) => {
                  const path = new URL(request.url).pathname;
                  const cookie =
                      request.headers.get("cookie") ===
                      `fumo_admin_session=${session}`;
                  if (request.headers.get("x-requested-with") !== "fumo-admin")
                      return Response.json(
                          { error: "forbidden" },
                          { status: 403 },
                      );

                  if (path === "/admin/api/session") {
                      if (request.method === "DELETE") {
                          authenticated = false;
                          return Response.json(
                              { status: "signed_out" },
                              {
                                  headers: {
                                      "Set-Cookie":
                                          "fumo_admin_session=; Path=/admin/; HttpOnly; SameSite=Strict; Max-Age=0",
                                  },
                              },
                          );
                      }
                      if (
                          request.headers.get("authorization") !==
                          "Bearer smoke-key"
                      )
                          return Response.json(
                              { error: "unauthorized" },
                              { status: 401 },
                          );
                      authenticated = true;
                      return Response.json(
                          { status: "authenticated" },
                          {
                              headers: {
                                  "Set-Cookie": `fumo_admin_session=${session}; Path=/admin/; HttpOnly; SameSite=Strict`,
                              },
                          },
                      );
                  }
                  if (!authenticated || !cookie)
                      return Response.json(
                          { error: "unauthorized" },
                          { status: 401 },
                      );

                  if (path === "/admin/api/usage")
                      return Response.json({ clients: {} });
                  if (path.endsWith("/auth/disconnect")) {
                      connected = false;
                      return Response.json({ status: "login_required" });
                  }
                  if (path.endsWith("/auth/start"))
                      return Response.json({
                          authorization_url: "https://example.com/authorize",
                          expires_in: 300,
                      });
                  if (path.endsWith("/auth/complete")) {
                      // SAFETY: Only this test's callback form calls the fixture, sending a JSON object with callback_url.
                      const body = (await request.json()) as {
                          callback_url: string;
                      };
                      expect(body.callback_url).toBe("http://localhost/callback?code=fixture");
                      connected = true;
                      return Response.json({ status: "connected" });
                  }
                  return Response.json({
                      accounts: [
                          {
                              id: "codex",
                              provider: "codex",
                              configured: false,
                              pending: false,
                              status: connected
                                  ? "connected"
                                  : "login_required",
                          },
                      ],
                  });
              },
          });

    const vite = external
        ? undefined
        : await createServer({
              server: {
                  host: "127.0.0.1",
                  port: 0,
                  proxy: { "/admin/api": `http://127.0.0.1:${fixture!.port}` },
              },
          });
    await vite?.listen();

    const browser = await chromium.launch({
        executablePath: process.env.CHROME_PATH || undefined,
    });
    try {
        const page = await browser.newPage();
        await page.goto(external ?? `${vite!.resolvedUrls!.local[0]}admin/`);
        await page
            .getByLabel("Admin key", { exact: true })
            .fill(process.env.ADMIN_KEY ?? "smoke-key");
        await page.getByRole("button", { name: "Unlock", exact: true }).click();
        await page
            .getByRole("button", { name: "Refresh", exact: true })
            .waitFor();
        expect(
            await page.getByRole("heading", { name: "Fumo admin" }).count(),
        ).toBe(1);
        await page.reload();
        await page
            .getByRole("button", { name: "Log out", exact: true })
            .waitFor();
        if (!external) {
            await page.getByRole("button", { name: "Log in", exact: true }).click();
            await page.getByRole("link", { name: "Open authorization page" }).waitFor();
            await page.getByLabel("Callback URL", { exact: true })
                .fill("http://localhost/callback?code=fixture");
            await page.getByRole("button", { name: "Complete", exact: true }).click();
            await page.getByRole("button", { name: "Disconnect", exact: true }).waitFor();
            expect(await page.getByText("Connected", { exact: true }).count()).toBe(1);
            await page.getByRole("button", { name: "Disconnect", exact: true }).click();
            await page.getByText("Login required", { exact: true }).waitFor();
        }

        await page
            .getByRole("button", { name: "Log out", exact: true })
            .click();
        await page.getByRole("button", { name: "Unlock", exact: true }).waitFor();
        await page.reload();
        await page.getByRole("button", { name: "Unlock", exact: true }).waitFor();
    } finally {
        await browser.close();
        await vite?.close();
        fixture?.stop(true);
    }
}, 60000);

test("client usage loads after unlock, drills down and retries the selected period", async () => {
    const vite = await createServer({ server: { host: "127.0.0.1", port: 0 } });
    await vite.listen();

    const browser = await chromium.launch({
        executablePath: process.env.CHROME_PATH || undefined,
    });
    try {
        const page = await browser.newPage({ viewport: { width: 360, height: 800 } });
        page.setDefaultTimeout(5000);

        const periods: string[] = [];
        let unlocked = false;
        const totals = {
            requests: 9,
            failures: 2,
            input_tokens: 120,
            cached_tokens: 30,
            output_tokens: 80,
            reasoning_tokens: 25,
            missing_usage: 1,
            last_used: 1735689600,
        };

        await page.route("**/admin/api/**", (route) => {
            const request = route.request();
            const url = new URL(request.url());
            if (url.pathname.endsWith("/session")) {
                unlocked = request.method() === "POST";
                return route.fulfill({ json: {} });
            }
            if (url.pathname.endsWith("/accounts"))
                return route.fulfill({
                    status: unlocked ? 200 : 401,
                    json: { accounts: [] },
                });
            periods.push(url.searchParams.get("period") ?? "");
            if (periods.length === 2)
                return route.fulfill({ status: 500, json: { error: "unavailable" } });
            return route.fulfill({
                json: {
                    clients: {
                        ["__proto__"]: {
                            ...totals,
                            upstreams: {
                                gateway: { ...totals, models: { example: totals } },
                            },
                        },
                    },
                },
            });
        });

        await page.goto(`${vite.resolvedUrls!.local[0]}admin/`);
        await page.getByLabel("Admin key").fill("test");
        expect(periods).toEqual([]);
        await page.getByRole("button", { name: "Unlock" }).click();
        const period = page.getByLabel("Usage period");
        await page.getByText("__proto__").click();
        expect(await period.inputValue()).toBe("month");
        await page.getByText("gateway", { exact: true }).click();
        await page.getByText("example", { exact: true }).waitFor();
        expect(await page.getByText("30 cached").count()).toBe(3);

        await period.selectOption("week");
        await page.getByText(/Could not load usage/).waitFor();
        expect(await page.getByText("No accounts.").isVisible()).toBe(true);
        await page.getByRole("button", { name: "Refresh usage" }).click();
        await page.getByText("__proto__").waitFor();
        expect(periods).toEqual(["month", "week", "week"]);

        await page.getByRole("button", { name: "Log out" }).click();
        await page.getByLabel("Admin key").waitFor();
        expect(await page.getByText("__proto__").count()).toBe(0);
    } finally {
        await browser.close();
        await vite.close();
    }
}, 30000);
