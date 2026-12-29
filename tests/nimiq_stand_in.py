"""A stand-in for a node of Nimiq's test network, on this computer alone: after tests/nimiq_model/mod.rs, for trials in which programs and not functions ask it.

It reads the whole transactions that the wallets send, keeps balances and locks by the rules of Nimiq's locks, counts the fee, takes a transaction only in the 7200 blocks from its start height
on, and lists what its real nodes list. It is no proof of what Nimiq does: it checks no signature and not whose key signed, its blocks come a hundred times faster (so those 7200 are 72 seconds
here), and its coins are invented here. What it is asked and does not know, what it cannot read, and what comes outside of its time is in `odd`.
"""
import hashlib
import http.server
import json
import threading
import time

LETTERS = '0123456789ABCDEFGHJKLMNPQRSTUVXY'
BASIC, HTLC, CREATES, SHA256 = 0, 2, 1, 3
BATCH, WINDOW = 60, 7200  # blocks: of a batch, and in which a transaction can enter (120 batches, src/nimiq.rs)


def blake(b):
    return hashlib.blake2b(b, digest_size=32).digest()


def write_address(a):
    n = int.from_bytes(a, 'big')
    t = ''.join(LETTERS[n >> 5 * i & 31] for i in reversed(range(32)))
    return f'NQ{98 - int("".join(str(int(x, 36)) for x in t + "NQ00")) % 97:02}{t}'


def terms(d):
    """of a lock with SHA-256: no other is made by the wallet"""
    if len(d) != 82 or d[40] != SHA256:
        raise ValueError('no lock with SHA-256')
    return dict(sender=write_address(d[:20]), recipient=write_address(d[20:40]), hash=d[41:73], rounds=d[73], timeout=int.from_bytes(d[74:], 'big'))


def read(b):
    """a transaction from its bytes, as a node lists it. ValueError: it is none"""
    at = 0

    def take(n):
        nonlocal at
        if at + n > len(b):
            raise ValueError('too short')
        at += n
        return b[at - n:at]

    def number(n):
        return int.from_bytes(take(n), 'big')

    def length():
        n = shift = 0
        while (x := number(1)) > 127:
            n, shift = n | (x & 127) << shift, shift + 7
        return n | x << shift
    if number(1) != 1:
        raise ValueError('not the extended form')
    sender, sender_type = take(20), number(1)
    if length():
        raise ValueError('data of the sender')
    recipient, recipient_type = take(20), number(1)
    data = take(length())
    value, fee, start, network, flags = number(8), number(8), number(4), number(1), number(1)
    proof = take(length())
    if at != len(b):
        raise ValueError('too long')

    def content(to):
        return (len(data).to_bytes(2, 'big') + data + sender + bytes([sender_type]) + to + bytes([recipient_type]) + value.to_bytes(8, 'big') + fee.to_bytes(8, 'big')
                + start.to_bytes(4, 'big') + bytes([network, flags, 0]))
    if flags == CREATES and (recipient_type != HTLC or recipient != blake(content(bytes(20)))[:20]):
        raise ValueError('the lock has another address than its terms give')
    return {'hash': blake(content(recipient)).hex(), 'from': write_address(sender), 'fromType': sender_type, 'to': write_address(recipient), 'toType': recipient_type, 'value': value,
            'fee': fee, 'senderData': '', 'recipientData': data.hex(), 'flags': flags, 'validityStartHeight': start, 'proof': proof.hex(), 'networkId': network}


def opens(proof, hash_):
    """a claim: the secret in it gives the hash of the lock"""
    return proof[:3] == bytes([0, 1, SHA256]) and proof[3:35] == hash_ and proof[35:36] == b'\x20' and hashlib.sha256(proof[36:68]).digest() == hash_


class Chain:
    def __init__(self, balance):
        self.height, self.balance, self.locks, self.all, self.waiting, self.odd = 100, dict(balance), {}, [], [], []
        self.guard, self.ends = threading.Lock(), threading.Event()
        self.server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), self.handler())
        self.url = f'http://127.0.0.1:{self.server.server_port}/'
        for f in (self.server.serve_forever, self.goes_on):
            threading.Thread(target=f, daemon=True).start()

    def stop(self):
        self.ends.set()
        self.server.shutdown()
        self.server.server_close()

    def goes_on(self):
        while not self.ends.wait(0.2):
            with self.guard:
                self.block(int(time.time() * 1000))
                self.height += 19  # so that what is in a block is final after a second

    def sent(self):
        """what the wallets have sent, in a block or not"""
        with self.guard:
            return [dict(t) for t in self.all + self.waiting]

    def has(self, address):
        with self.guard:
            return self.balance.get(address, 0)

    def block(self, now):
        self.height += 1
        waiting, self.waiting = self.waiting, []
        for t in waiting:
            if not t['validityStartHeight'] <= self.height < t['validityStartHeight'] + WINDOW:  # such a one is in no block, so nothing lists it
                self.odd.append(f'{t["hash"]}: valid from {t["validityStartHeight"]} on, and the height is {self.height}')
                continue
            try:
                good = self.goes_in(t, now)
            except (ValueError, IndexError) as e:
                self.odd.append(f'{t["hash"]}: {e!r}')
                good = False
            t['blockNumber'], t['executionResult'] = self.height, good
            self.all.append(t)

    def goes_in(self, t, now):
        of, to, value, all_ = t['from'], t['to'], t['value'], t['value'] + t['fee']
        if t['flags'] == CREATES:
            lock = terms(bytes.fromhex(t['recipientData']))
            if self.balance.get(of, 0) < all_:
                return False
            self.balance[of] -= all_
            self.locks[to] = lock, value
            return True
        lock, held = self.locks.get(of, (None, 0))
        if not lock or held != all_:
            return False
        proof = bytes.fromhex(t['proof'])
        if not (lock['timeout'] >= now and to == lock['recipient'] and opens(proof, lock['hash']) if proof[0] == 0 else lock['timeout'] < now and to == lock['sender']):
            return False
        del self.locks[of]
        self.balance[to] = self.balance.get(to, 0) + value
        return True

    def say(self, method, p):
        if method == 'getNetworkId':
            return 'TestAlbatross'
        if method == 'getBlockNumber':
            return self.height
        if method == 'getLatestBlock':
            return {'batch': -(-self.height // BATCH)}
        if method == 'getBlockByNumber':
            return {'batch': -(-p[0] // BATCH)}
        if method == 'getTransactionByHash':
            return next((t for t in self.all if t['hash'] == p[0]), None)
        if method == 'getTransactionsByAddress':  # a lock is listed for the one who paid and for the lock itself, not for its recipient
            l = [t for t in reversed(self.all) if p[0] in (t['from'], t['to'])]
            if p[2] is not None:
                l = l[next((i + 1 for i, t in enumerate(l) if t['hash'] == p[2]), len(l)):]
            return l[:p[1]]
        if method == 'getAccountByAddress':
            return {'type': 'htlc', 'balance': self.locks[p[0]][1]} if p[0] in self.locks else {'type': 'basic', 'balance': self.balance.get(p[0], 0)}
        if method == 'sendRawTransaction':
            t = read(bytes.fromhex(p[0]))
            if t['networkId'] != 5:
                raise ValueError(f'for network {t["networkId"]}')
            if any(x['hash'] == t['hash'] for x in self.all + self.waiting):
                return None
            self.waiting.append(t)
            return t['hash']
        raise ValueError('not known here')

    def handler(chain):
        class Handler(http.server.BaseHTTPRequestHandler):
            def do_POST(self):
                asked = json.loads(self.rfile.read(int(self.headers['content-length'])))
                with chain.guard:
                    try:
                        said = chain.say(asked['method'], asked['params'])
                    except (ValueError, KeyError, IndexError, TypeError) as e:
                        chain.odd.append(f'{asked["method"]}: {e!r}')
                        said = None
                answer = json.dumps({'jsonrpc': '2.0', 'id': asked['id'], **({'error': {'code': -1}} if said is None else {'result': {'data': said}})}).encode()
                self.send_response(200)
                self.send_header('content-type', 'application/json')
                self.send_header('content-length', str(len(answer)))
                self.end_headers()
                self.wfile.write(answer)

            def log_message(self, *_):
                pass
        return Handler


def check():
    """the bytes that a node of Nimiq's test network has read (tests/nimiq_rules.rs) are read here the same, and a lock opens as theirs do: with the secret, or for its sender once its time is over"""
    import pathlib
    import re
    known = re.findall(r'\([lcb], "([0-9a-f]{64})", "([0-9a-f]{300,})"\)', pathlib.Path(__file__).with_name('nimiq_rules.rs').read_text(encoding='utf-8'))
    assert len(known) == 3, 'the three transactions are not found in nimiq_rules.rs'
    lock, claim, back = [read(bytes.fromhex(b)) for _, b in known]
    assert [x['hash'] for x in (lock, claim, back)] == [h for h, _ in known]
    end, payer, payee, at = terms(bytes.fromhex(lock['recipientData']))['timeout'], lock['from'], claim['to'], lock['to']
    assert end == 1_900_000_000_000 and terms(bytes.fromhex(lock['recipientData']))['recipient'] == payee and claim['from'] == back['from'] == at
    wrong = {**claim, 'proof': claim['proof'].replace('01' * 32, '02' * 32)}
    for t, now, good in ((claim, end, True), (claim, end + 1, False), (wrong, end, False), (back, end, False), (back, end + 1, True)):
        c = Chain({payer: 1000})
        try:
            with c.guard:
                assert c.goes_in(lock, 0) and c.balance[payer] == 0 and not c.goes_in(lock, 0)
                assert c.goes_in(t, now) is good and c.balance.get(t['to'], 0) == (1000 if good else 0) and (at in c.locks) is not good
        finally:
            c.stop()

    def one(t, height=None, has=1000, held=False):
        """in a chain of its own, whose next block has this height (None: the first one that can take it): what is left of the balance, what the lock holds, what the other one has, and how much was odd"""
        c = Chain({payer: has})
        try:
            with c.guard:
                assert not held or c.goes_in(lock, 0)
                c.height, c.waiting = (t['validityStartHeight'] if height is None else height) - 1, [dict(t)]
                c.block(0)
                assert not c.waiting
                return c.balance[payer], c.locks.get(at, (0, 0))[1], c.balance.get(payee, 0), len(c.odd)
        finally:
            c.stop()
    start = lock['validityStartHeight']
    assert [one(lock, h) for h in (start - 1, start, start + WINDOW - 1, start + WINDOW)] == [(1000, 0, 0, 1), (0, 1000, 0, 0), (0, 1000, 0, 0), (1000, 0, 0, 1)], 'the time of a transaction'
    dear = {'fee': 1}
    assert [one({**lock, **dear}), one({**lock, **dear}, has=1001)] == [(1000, 0, 0, 0), (0, 1000, 0, 0)], 'the fee of a lock'
    assert [one({**claim, **dear}, held=True), one({**claim, **dear, 'value': 999}, held=True)] == [(0, 1000, 0, 0), (0, 0, 999, 0)], 'the fee of a claim'
    assert [one({**claim, 'proof': ''}, held=True), one({**lock, 'recipientData': 'ab'})] == [(0, 1000, 0, 1), (1000, 0, 0, 1)], 'what cannot be read is said, and changes nothing'
    for bad in (b'', bytes.fromhex(known[0][1])[:-1], bytes.fromhex(known[0][1]) + b'\0', bytes.fromhex(known[0][1]).replace(b'\x03\xe8', b'\x03\xe9')):
        try:
            read(bad)
        except ValueError:
            continue
        raise AssertionError('read, although it is damaged')


if __name__ == '__main__':
    check()
    print('the stand-in reads what a node of Nimiq has read, and keeps the rules of its locks')
