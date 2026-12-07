local function snapshot(key)
    local kind = redis.call('TYPE', key).ok
    if kind == 'none' then return false end
    local dump = redis.call('DUMP', key)
    local value
    if kind == 'string' then value = redis.call('GET', key)
    elseif kind == 'list' then value = redis.call('LRANGE', key, 0, -1)
    elseif kind == 'hash' then value = redis.call('HGETALL', key)
    elseif kind == 'set' then value = redis.call('SMEMBERS', key)
    elseif kind == 'zset' then value = redis.call('ZRANGE', key, 0, -1, 'WITHSCORES')
    elseif kind == 'stream' then value = redis.call('XRANGE', key, '-', '+')
    else value = dump end
    return {kind, redis.call('PTTL', key), redis.sha1hex(dump), value}
end

if #KEYS == 1 then return snapshot(KEYS[1]) end
local snapshots = {}
for i, key in ipairs(KEYS) do snapshots[i] = snapshot(key) end
return snapshots
