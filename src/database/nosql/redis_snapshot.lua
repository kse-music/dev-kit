local kind = redis.call('TYPE', KEYS[1]).ok
if kind == 'none' then return false end
local value
if kind == 'string' then value = redis.call('GET', KEYS[1])
elseif kind == 'list' then value = redis.call('LRANGE', KEYS[1], 0, -1)
elseif kind == 'hash' then value = redis.call('HGETALL', KEYS[1])
elseif kind == 'set' then value = redis.call('SMEMBERS', KEYS[1])
elseif kind == 'zset' then value = redis.call('ZRANGE', KEYS[1], 0, -1, 'WITHSCORES')
elseif kind == 'stream' then value = redis.call('XRANGE', KEYS[1], '-', '+')
else value = redis.call('DUMP', KEYS[1]) end
return {kind, redis.call('PTTL', KEYS[1]), redis.sha1hex(redis.call('DUMP', KEYS[1])), value}
