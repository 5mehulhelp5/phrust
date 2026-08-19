# Differential testing

## The problem

"Is our `$_SERVER` correct?" cannot be answered by reading the code. Neither can
"does `list[]=x&list[]=y` produce the same array a real web server would?" These
are questions about matching an existing implementation's behaviour, including
its accidents, and the only honest answer comes from running both.

So phrust does not assert what request variables *should* be. It runs the same
fixture through a reference PHP SAPI and diffs the result.

```
                 ┌─ phrust  ──► $_SERVER $_GET $_POST $_COOKIE $_FILES ─┐
same request ────┤                                                       ├─► diff
                 └─ php-cgi ──► $_SERVER $_GET $_POST $_COOKIE $_FILES ─┘
```

An empty diff is the passing condition.

## Why `php-cgi` and not `php-fpm`

fpm's request-variable handling descends from the cgi SAPI, and `php-cgi` can be
driven with an environment and a pipe rather than a FastCGI client. That keeps
the harness small enough to trust.

The honest limitation: this compares against the **cgi** SAPI, not fpm itself.
Somewhere the two have diverged, and this harness would not see it. Comparing
against fpm would need a FastCGI client, which is a worthwhile upgrade if a
divergence is ever suspected.

## Keeping the comparison honest

Three things stop this from being a test that passes while proving nothing.

**1. The reference gets exactly phrust's raw material.** The CGI variables
phrust reports are replayed into `php-cgi`'s environment, and the request body
goes to its stdin byte for byte. Both SAPIs therefore parse identical input, and
any difference is a difference in *parsing*, which is the risky part.

For multipart the body is constructed by hand rather than with `curl -F`,
because `-F` invents its own boundary and there would be no way to hand the same
bytes to the reference.

**2. Vacuity guards.** Before comparing, the test asserts both dumps actually
contain data. An empty diff between two empty dumps would otherwise pass
forever. This guard has already earned itself: it caught the harness sending no
array parameters at all, because `curl` treats `[` and `]` as URL globbing and
silently rewrote the request. `-g` fixes it.

**3. The comparison is itself tested.** `the_comparison_detects_real_differences`
feeds `differences()` a known-divergent pair and asserts it reports differing
values, keys missing from either side, and that exempt keys are ignored while
matching ones stay quiet.

## The exempt list

Every exemption is a claim that a difference there is legitimate. They are kept
few and justified:

| Key | Why it may differ |
|---|---|
| `REQUEST_TIME`, `REQUEST_TIME_FLOAT` | Wall clock; different by construction. |
| `SERVER_SOFTWARE` | Identifies the server, so it must differ. |
| `REDIRECT_STATUS` | cgi-only; the flag saying a web server invoked it. |
| `PATH_INFO`, `PATH_TRANSLATED`, `ORIG_*` | cgi derives these from its own invocation path. |

Keys inherited from the process environment are also skipped — `php-cgi` is run
with a cleared environment, and `PATH` or `HOME` are not request data.

Everything else must match exactly, `$_GET`, `$_POST`, `$_COOKIE` and `$_FILES`
included, with no exemptions at all.

## What is covered

- Repeated keys (`a=1&a=2`)
- Array syntax, flat and nested (`list[]=x`, `map[k][j]=deep`)
- Percent-encoding and non-ASCII (`%C3%A9%20caf%C3%A9`)
- `+` as space
- Empty values (`empty=`)
- Multiple cookies in one header, including an empty one
- `application/x-www-form-urlencoded` bodies with all of the above
- `multipart/form-data` with array field names and a file upload

## Running it

```bash
docker compose run --rm dev cargo test -p phrust --test differential -- --test-threads=1
```
