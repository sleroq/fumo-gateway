import {
    createMemo,
    createSignal,
    Errored,
    For,
    Loading,
    onCleanup,
    Show,
} from "solid-js";

type Totals = {
    requests: number;
    failures: number;
    input_tokens: number;
    cached_tokens: number;
    output_tokens: number;
    reasoning_tokens: number;
    missing_usage: number;
    last_used: number | null;
};
type Upstream = Totals & { models: Record<string, Totals> };
type Client = Totals & { upstreams: Record<string, Upstream> };
type LoadUsage = (
    period: string,
    signal: AbortSignal,
) => Promise<{ clients: Record<string, Client> }>;

export function Usage(props: { load: LoadUsage }) {
    const [query, setQuery] = createSignal({ period: "month" });

    return (
        <section class="usage" aria-label="Client usage">
            <header>
                <h2>Client usage</h2>
                <div class="actions">
                    <select
                        aria-label="Usage period"
                        value={query().period}
                        onChange={(event) =>
                            setQuery({ period: event.currentTarget.value })
                        }
                    >
                        <option value="day">Today</option>
                        <option value="week">This week</option>
                        <option value="month">This month</option>
                        <option value="all">All time</option>
                    </select>
                    <button onClick={() => setQuery({ ...query() })}>
                        Refresh usage
                    </button>
                </div>
            </header>
            <p>
                UTC · Weeks start Monday. Input tokens include cached tokens;
                output tokens include reasoning tokens.
            </p>
            <Show keyed when={query()}>
                {(current) => (
                    <Errored
                        fallback={
                            <p role="status">Could not load usage. Refresh to retry.</p>
                        }
                    >
                        <Loading fallback={<p role="status">Loading usage…</p>}>
                            <Results period={current.period} load={props.load} />
                        </Loading>
                    </Errored>
                )}
            </Show>
        </section>
    );
}

function Results(props: { period: string; load: LoadUsage }) {
    const controller = new AbortController();
    onCleanup(() => controller.abort());

    const clients = createMemo(async () => {
        const data = await props.load(props.period, controller.signal);
        return Object.entries(data.clients).sort(
            ([, a], [, b]) => b.requests - a.requests,
        );
    });

    return (
        <For each={clients()} fallback={<p>No clients configured. Add a client key to track usage.</p>}>
            {([label, client]) => (
                <Show
                    when={Object.keys(client.upstreams).length}
                    fallback={<Row name={label} totals={client} />}
                >
                    <details>
                        <summary><Row name={label} totals={client} /></summary>
                        <For each={Object.entries(client.upstreams)}>
                            {([name, upstream]) => (
                                <details>
                                    <summary>
                                        <Row
                                            kind="Upstream"
                                            name={name}
                                            totals={upstream}
                                        />
                                    </summary>
                                    <For each={Object.entries(upstream.models)}>
                                        {([model, totals]) => (
                                            <Row
                                                kind="Model"
                                                name={model}
                                                totals={totals}
                                            />
                                        )}
                                    </For>
                                </details>
                            )}
                        </For>
                    </details>
                </Show>
            )}
        </For>
    );
}

function lastUsed(seconds: number | null) {
    if (seconds === null) return "No activity";
    const utc = new Date(seconds * 1000).toISOString();
    return `Last used ${utc.slice(0, 10)} ${utc.slice(11, 16)}`;
}

function Row(props: { name: string; kind?: string; totals: Totals }) {
    const totals = () => props.totals;
    return (
        <span class="usage-row">
            <span>
                <Show when={props.kind}>{props.kind} · </Show>
                <strong><bdi>{props.name || '""'}</bdi></strong>
                <small>{lastUsed(totals().last_used)}</small>
            </span>
            <span>
                {totals().requests.toLocaleString()} {totals().requests === 1 ? "request" : "requests"}
                <small>{totals().failures.toLocaleString()} failed</small>
                <Show when={totals().missing_usage > 0}>
                    <small>{totals().missing_usage.toLocaleString()} missing usage</small>
                </Show>
            </span>
            <span>
                {totals().input_tokens.toLocaleString()} input
                <small>{totals().cached_tokens.toLocaleString()} cached</small>
            </span>
            <span>
                {totals().output_tokens.toLocaleString()} output
                <small>{totals().reasoning_tokens.toLocaleString()} reasoning</small>
            </span>
        </span>
    );
}
