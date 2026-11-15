local mode, expected, ttl, kind = ARGV[1], ARGV[2], ARGV[3], ARGV[4]
local original = redis.call('DUMP', KEYS[1])
if mode == 'insert' then
    if original then return {0, '键已存在，未覆盖'} end
elseif not original or redis.sha1hex(original) ~= expected then
    return {0, '键已被修改、删除或过期，请刷新后重试'}
end
if mode == 'delete' then redis.call('DEL', KEYS[1]); return {1, ''} end
if redis.call('EXISTS', KEYS[2]) ~= 0 then return {0, '临时键冲突，请重试'} end
local deadline = false
if ttl == 'keep' then
    ttl = redis.call('PTTL', KEYS[1])
    if ttl > 0 then
        local now = redis.call('TIME')
        deadline = tonumber(now[1]) * 1000 + math.floor(tonumber(now[2]) / 1000) + ttl
    end
else ttl = tonumber(ttl) end
if ttl ~= -1 and ttl <= 0 then return {0, '键即将过期，请刷新后重试'} end
local function failed(reply)
    if type(reply) == 'table' and reply.err then
        redis.pcall('DEL', KEYS[2])
        return {0, reply.err}
    end
end
if kind == 'stream' and mode == 'update' then
    local result = redis.pcall('RESTORE', KEYS[2], 60000, original)
    local error = failed(result)
    if error then return error end
end
local count, position = tonumber(ARGV[5]), 6
for i = 1, count do
    local size = tonumber(ARGV[position]); position = position + 1
    local command = {}
    for j = 1, size do command[j] = ARGV[position]; position = position + 1 end
    local result = redis.pcall(command[1], KEYS[2], unpack(command, 2))
    local error = failed(result)
    if error then return error end
    local expiry = redis.pcall('PEXPIRE', KEYS[2], 60000)
    error = failed(expiry)
    if error then return error end
end
if ttl == -1 then
    local error = failed(redis.pcall('PERSIST', KEYS[2]))
    if error then return error end
else
    local error = failed(redis.pcall(deadline and 'PEXPIREAT' or 'PEXPIRE', KEYS[2], deadline or ttl))
    if error then return error end
end
local error = failed(redis.pcall('RENAME', KEYS[2], KEYS[1]))
if error then return error end
return {1, ''}
