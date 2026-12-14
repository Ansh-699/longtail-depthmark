#!/usr/bin/env python3
"""Writes the *.sample.json files next to it.

These are NOT recordings. CoinGecko's onchain endpoints need a key and none
was available when this was written, so the files use invented sectors in
the documented response shapes. The original nine Solana tokens were chosen
to exercise every branch of the depth method (see README.md here). Trade
tapes come from a simulated pool. Rerun after changing a scenario:

    python3 services/depthmarkd/fixtures/make_samples.py
"""
import json
from datetime import datetime, timezone
from pathlib import Path

HERE = Path(__file__).resolve().parent
NOW = 1_796_817_600  # 2026-12-09 12:00 UTC, the `NOW` of the tests
USDC = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"
USDT = "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB"
WSOL = "So11111111111111111111111111111111111111112"
QUOTE_PRICE = {USDC: 1.0, USDT: 1.0, WSOL: 61.64}
ALPHABET = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"


def b58(data: bytes) -> str:
    number = int.from_bytes(data, "big")
    out = ""
    while number:
        number, digit = divmod(number, 58)
        out = ALPHABET[digit] + out
    return "1" * (len(data) - len(data.lstrip(b"\0"))) + out


def mint(i: int) -> str:
    return b58(bytes([i]) * 32)


def pool_address(i: int, k: int) -> str:
    return b58(bytes([100 + i * 4 + k]) * 32)


def iso(unix: int) -> str:
    return datetime.fromtimestamp(unix, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


DAY = 86_400
# symbol, name, market cap, fdv, price, pools:
#   (dex, quote mint, quote-side dollars, age in hours, 24 h volume,
#    depth the pool trades like or None for no trades, sells on the tape)
TOKENS = [
    ("AAA", "Alpha Agents", 400e6, 900e6, 0.82, [
        ("raydium", USDC, 2_000_000, 200 * 24, 800_000, 2_000_000, 12),
        ("orca", USDC, 300_000, 200 * 24, 500_000, 2_400_000, 12),
    ]),
    ("BBB", "Beta Brain", 250e6, 250e6, 3.1, [
        ("raydium-clmm", USDC, 150_000, 30 * 24, 300_000, 1_200_000, 12),
    ]),
    ("CCC", "Cortex Coin", 120e6, 400e6, 0.0421, [
        ("raydium", USDC, 900_000, 200 * 24, 90_000, None, 0),
    ]),
    ("DDD", "Deep Dream", 80e6, 80e6, 0.0077, [
        # A bin pool: half a million by composition, far from the price.
        ("meteora", USDC, 500_000, 200 * 24, 20_000, 6_000, 12),
    ]),
    ("EEE", "Echo Engine", 60e6, 61e6, 1.47, [
        ("raydium", USDC, 600_000, 200 * 24, 40_000, 600_000, 3),
    ]),
    ("FFF", "Fathom", None, 30e6, 0.0003, [
        ("pumpswap", WSOL, 550_000, 200 * 24, 70_000, None, 0),
        ("raydium", USDC, 400_000, 10, 150_000, None, 0),
    ]),
    ("GGG", "Ghost Graph", 15e6, 40e6, 0.19, [
        ("orca", USDC, 250_000, 200 * 24, 30_000, 2_000_000, 3),
    ]),
    ("HHH", "Hive Hand", 9e6, 9e6, 0.064, [
        ("raydium", WSOL, 700_000, 200 * 24, 60_000, None, 0),
    ]),
    ("III", "Iris", 5e6, 12e6, 0.0052, [
        ("raydium", USDT, 520_000, 200 * 24, 25_000, None, 0),
    ]),
    ("GPU", "Grid Power", 135e6, 190e6, 4.27, [
        ("raydium", USDC, 4_500_000, 150 * 24, 520_000, None, 0),
    ]),
    ("CPU", "Cloud Processing", 40e6, 70e6, 0.136, [
        ("pumpswap", WSOL, 1_200_000, 100 * 24, 170_000, None, 0),
    ]),
    ("ARC", "Archive Relay", 45e6, 80e6, 1.12, [
        ("raydium", USDC, 1_800_000, 130 * 24, 125_000, None, 0),
    ]),
    ("MAP", "Mesh Atlas", 80e6, 125e6, 0.526, [
        ("pumpswap", USDC, 1_000_000, 90 * 24, 140_000, None, 0),
    ]),
]

# Overlapping invented sectors share a token's mint, prices and pool history.
SECTORS = {
    "artificial-intelligence": "aaa bbb ccc ddd eee fff ggg hhh iii jjj",
    "sample-cloud-compute": "aaa ccc eee hhh gpu cpu",
    "sample-data-networks": "ccc fff iii arc map",
}

# The invented sectors' names, and one category no sample coin is in.
CATEGORY_NAMES = {
    "artificial-intelligence": "Artificial Intelligence (AI)",
    "sample-cloud-compute": "Cloud Compute (sample)",
    "sample-data-networks": "Data Networks (sample)",
    "sample-empty": "Empty (sample)",
}

FEE = 0.0025


def tape(token: str, quote: str, price: float, depth: float, sells: int):
    """Buys restore the pool, then a sell: `sells` times. Each trade executes
    at the pool's average price with a 0.25% fee against the trader, as a
    trade feed shows it."""
    x, y = depth / price, depth
    rows, time = [], NOW - 20 * 3_600

    def row(kind, usd, executed):
        nonlocal time
        time += 41
        sold, bought = (token, quote) if kind == "sell" else (quote, token)
        prices = (executed, QUOTE_PRICE[quote]) if kind == "sell" else (QUOTE_PRICE[quote], executed)
        rows.append({
            "id": f"solana_{len(rows)}_{time}", "type": "trade",
            "attributes": {
                "block_number": 300_000_000 + len(rows),
                "tx_hash": b58(bytes([len(rows) % 250 + 1]) * 64),
                "tx_from_address": b58(bytes([200]) * 32),
                "from_token_address": sold, "to_token_address": bought,
                "price_from_in_usd": f"{prices[0]:.12g}", "price_to_in_usd": f"{prices[1]:.12g}",
                "block_timestamp": iso(time), "kind": kind, "volume_in_usd": f"{usd:.6f}",
            },
        })

    for i in range(1, sells + 1):
        size = depth * 0.002 * i
        # Arbitrage buys the pool back, the last piece a small one.
        for usd in (size * 0.98, size * 0.02):
            dx = x * usd / (y + usd)
            x, y = x - dx, y + usd
            row("buy", usd, usd / dx * (1 + FEE))
        dx = x * size / (y - size)
        x, y = x + dx, y - size
        row("sell", size, size / dx * (1 - FEE))
    rows.reverse()  # newest first, as the API answers
    return {"data": rows}


def write(name: str, value):
    (HERE / name).write_text(json.dumps(value, indent=1) + "\n")


def main():
    markets, coins, tokens, pools = [], [], [], []
    by_token = {}
    for i, (symbol, name, cap, fdv, price, token_pools) in enumerate(TOKENS, start=1):
        coin_id = name.lower().replace(" ", "-")
        markets.append({
            "id": coin_id, "symbol": symbol.lower(), "name": name, "current_price": price,
            "market_cap": cap, "fully_diluted_valuation": fdv, "total_volume": 1e6,
            "last_updated": iso(NOW - 60),
        })
        coins.append({"id": coin_id, "symbol": symbol.lower(), "name": name, "platforms": {"solana": mint(i)}})
        addresses = [pool_address(i, k) for k in range(len(token_pools))]
        tokens.append({
            "id": f"solana_{mint(i)}", "type": "token",
            "attributes": {
                "address": mint(i), "name": name, "symbol": symbol, "decimals": 6,
                "coingecko_coin_id": coin_id, "price_usd": f"{price}",
                "fdv_usd": f"{fdv}", "market_cap_usd": None if cap is None else f"{cap}",
                "total_reserve_in_usd": f"{sum(2 * p[2] for p in token_pools)}",
                "volume_usd": {"h24": f"{sum(p[4] for p in token_pools)}"},
            },
            "relationships": {"top_pools": {"data": [{"id": f"solana_{a}", "type": "pool"} for a in addresses]}},
        })
        for address, (dex, quote, quote_usd, age_h, volume, depth, sells) in zip(addresses, token_pools):
            pools.append({
                "id": f"solana_{address}", "type": "pool",
                "attributes": {
                    "address": address, "name": f"{symbol} / {'SOL' if quote == WSOL else 'USD'}",
                    "base_token_price_usd": f"{price}", "quote_token_price_usd": f"{QUOTE_PRICE[quote]}",
                    "pool_created_at": iso(NOW - age_h * 3_600),
                    "reserve_in_usd": f"{2 * quote_usd}",
                    "base_token_liquidity_usd": f"{quote_usd}", "quote_token_liquidity_usd": f"{quote_usd}",
                    "volume_usd": {"h24": f"{volume}"},
                },
                "relationships": {
                    "base_token": {"data": {"id": f"solana_{mint(i)}", "type": "token"}},
                    "quote_token": {"data": {"id": f"solana_{quote}", "type": "token"}},
                    "dex": {"data": {"id": dex, "type": "dex"}},
                },
            })
            # The token's own list of pools carries no composition: that
            # comes from pools/multi.
            listed = json.loads(json.dumps(pools[-1]))
            for key in ("base_token_liquidity_usd", "quote_token_liquidity_usd"):
                del listed["attributes"][key]
            by_token.setdefault(mint(i), []).append(listed)
            if depth is not None:
                write(f"trades.{address}.sample.json", tape(mint(i), quote, price, depth, sells))
        # Thirty daily closes of each pool: a slow drift that differs by
        # token, newest first.
        candles = []
        for day in range(30):
            close = price * (1 + 0.004 * (i - 5) * (day - 29) / 2 + 0.01 * ((day * (i + 2)) % 5 - 2))
            candles.append([NOW - (29 - day) * DAY - NOW % DAY, close, close * 1.02, close * 0.98, close, 50_000.0])
        candles.reverse()
        for address in addresses:
            write(f"ohlcv.{address}.sample.json", {"data": {"id": "x", "type": "ohlcv_request_response", "attributes": {"ohlcv_list": candles}}})

    # A coin of the sector that is not on Solana.
    markets.append({"id": "jolt", "symbol": "jjj", "name": "Jolt", "current_price": 2.0, "market_cap": 700e6, "fully_diluted_valuation": 700e6})
    coins.append({"id": "jolt", "symbol": "jjj", "name": "Jolt", "platforms": {"ethereum": "0x00000000000000000000000000000000000000aa"}})
    markets.sort(key=lambda row: -(row["market_cap"] or 0))
    for category, members in SECTORS.items():
        write(f"coins-markets.{category}.sample.json", [row for row in markets if row["symbol"] in members.split()])
    write("coins-list.sample.json", coins)
    # The category list, in the shape of coins/categories/list.
    write("coins-categories.sample.json", [
        {"category_id": category, "name": name} for category, name in CATEGORY_NAMES.items()
    ])
    write("tokens-multi.sample.json", {"data": tokens})
    write("pools-multi.sample.json", {"data": pools})
    for token, listed in by_token.items():
        write(f"token-pools.{token}.sample.json", {"data": listed})

    # Aggregator quotes in Jupiter's quote shape, for `depthmarkd audit`:
    # selling into the depth each token really trades like, at four sizes.
    quotes = {}
    for i, (symbol, _, _, _, price, token_pools) in enumerate(TOKENS, start=1):
        depth = sum(p[5] if p[5] is not None else p[2] for p in token_pools if p[3] >= 72 and not (p[5] is not None and p[6] < 5 and p[0] not in ("raydium", "pumpswap")))
        if depth <= 0:
            continue
        quotes[mint(i)] = [{
            "inputMint": mint(i), "outputMint": USDC, "swapMode": "ExactIn",
            "inAmount": str(int(depth * e / (1 - e) / price * 1e6)),
            "outAmount": str(int(depth * e * 1e6)),
            "priceImpactPct": f"{e:.6f}", "slippageBps": 50,
        } for e in (0.002, 0.005, 0.02, 0.05)]
    write("jupiter-quotes.sample.json", quotes)


if __name__ == "__main__":
    main()
