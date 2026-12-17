<?php
declare(strict_types=1);

use Amp\Http\Client\Connection\ConnectionLimitingPool;
use Amp\Http\Client\HttpClient;
use Amp\Http\Client\HttpClientBuilder;
use Amp\Http\Client\HttpException;
use Amp\Http\Client\Request;
use Amp\Http\Client\TimeoutException;
use Amp\Mysql\MysqlConfig;
use Amp\Mysql\MysqlConnectionPool;
use Amp\Sql\SqlException;
use Amp\Sql\SqlQueryError;

require __DIR__.'/vendor/autoload.php';

// Both servers use the same AMPHP clients and lookups. A regular worker
// drives the event loop until its sole request finishes.
final readonly class Clients
{
    private App $base;
    private string $endpoint;
    private HttpClient $http;
    private ConnectionLimitingPool $connections;
    private MysqlConnectionPool $db;

    public function __construct(int $slots)
    {
        $this->base = new App();
        $port = (int) getenv('RC2_BACKEND_PORT');
        $password = getenv('RC2_FIXTURE_PASSWORD');
        if ($port < 1 || $port > 65535 || !$password) {
            throw new RuntimeException('Run the isolated HTTP and MariaDB fixtures');
        }
        $this->endpoint = "http://127.0.0.1:$port/lookup/";
        $this->connections = ConnectionLimitingPool::byAuthority($slots);
        $this->http = (new HttpClientBuilder())->usingPool($this->connections)
            ->followRedirects(0)->retry(0)->build();
        $this->db = new MysqlConnectionPool(new MysqlConfig(
            host: '127.0.0.1', user: 'rc2', password: $password, database: 'rc2'
        ), maxConnections: $slots);
    }

    private function http(string $key): void
    {
        $request = new Request($this->endpoint.$key);
        $request->setTcpConnectTimeout(0.5);
        $request->setTransferTimeout(0.5);
        $request->setBodySizeLimit(1024);
        $response = $this->http->request($request);
        $body = $response->getBody()->buffer();
        if ($response->getStatus() !== 200 || $body !== $key) {
            throw new HttpException('Incorrect HTTP fixture response');
        }
    }

    private function read(string $key, bool $delay): array
    {
        $id = hexdec(substr($key, 0, 2));
        $sql = 'SELECT title, ? AS marker, CONNECTION_ID() AS link,
            CAST(UNIX_TIMESTAMP(NOW(6)) * 1000000 AS UNSIGNED) AS started'
            .($delay ? ', SLEEP(0.020) AS waited' : '').' FROM items WHERE id = ?';
        $result = $this->db->execute($sql, [$key, $id]);
        $row = $result->fetchRow();
        if (!$row || $row['title'] !== "item-$id" || $row['marker'] !== $key ||
            ($delay && (int) $row['waited'] !== 0) || $result->fetchRow() !== null) {
            throw new RuntimeException('Incorrect SQL fixture response');
        }
        return $row;
    }

    public function handle(Input $input): array
    {
        if ($input->path === '/state') {
            [$status, $json] = $this->base->handle($input);
            $info = json_decode($json, true, flags: JSON_THROW_ON_ERROR);
            $info['http_open'] = $this->connections->getOpenConnectionCount();
            $info['sql_open'] = $this->db->getConnectionCount();
            $info['sql_idle'] = $this->db->getIdleConnectionCount();
            return [$status, json_encode($info, JSON_THROW_ON_ERROR)];
        }
        if ($input->path === '/json') {
            return $this->base->handle($input);
        }
        $label = $input->header('X-Probe');
        $key = hash('sha256', $label."\0".$input->body);
        $row = null;
        try {
            switch ($input->path) {
                case '/http':
                    $this->http($key);
                    break;
                case '/sql':
                    $row = $this->read($key, true);
                    break;
                case '/read':
                    $row = $this->read($key, false);
                    break;
                case '/combined':
                    $this->http($key);
                    $row = $this->read($key, false);
                    break;
                case '/sql-timeout':
                    // The fixture sets a 500 ms server-side statement deadline.
                    $this->db->query('SELECT SLEEP(1)')->fetchRow();
                    throw new LogicException('Expected a database timeout');
                default:
                    return [404, '{"error":"unknown route"}'];
            }
        } catch (TimeoutException) {
            throw new TimedOut();
        } catch (SqlQueryError $e) {
            if (str_starts_with($e->getMessage(), 'MySQL error (1969)')) {
                throw new TimedOut();
            }
            throw $e;
        } catch (HttpException|SqlException) {
            return [502, '{"error":"upstream failed"}'];
        }
        if ($label === '') {
            return [200, json_encode(['message' => 'Hello, World!'], JSON_THROW_ON_ERROR)];
        }
        return [200, json_encode([
            'boot' => $this->base->boot, 'key' => $key, 'label' => $input->header('X-Probe'),
            'query' => $input->query, 'hash' => hash('sha256', $input->body), 'row' => $row,
        ], JSON_THROW_ON_ERROR)];
    }

    public function close(): void
    {
        $this->db->close();
    }
}
