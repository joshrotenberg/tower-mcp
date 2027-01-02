// Replay fixture, used for the original and the port alike: serves a small GraphQL API on
// 127.0.0.1:8821 (so no call leaves the machine), then loads the server entry given as argv[2].
const http = require('node:http')
const path = require('node:path')
const { createRequire } = require('node:module')

const entry = path.resolve(process.argv[2])
const { buildSchema, graphql } = createRequire(entry)('graphql')

const schema = buildSchema(`
  "A continent of the fixture."
  type Continent { code: ID! name: String! countries: [Country!]! }
  "A country of the fixture."
  type Country { code: ID! name: String! capital: String continent: Continent! }
  type Query {
    "All countries."
    countries: [Country!]!
    "One country by its code."
    country(code: ID!): Country
    continents: [Continent!]!
  }
  type Mutation { renameCountry(code: ID!, name: String!): Country }
`)
const continents = [{ code: 'EU', name: 'Europe' }, { code: 'OC', name: 'Oceania' }]
const countries = [
  { code: 'FR', name: 'France', capital: 'Paris', continent: 'EU' },
  { code: 'DE', name: 'Germany', capital: 'Berlin', continent: 'EU' },
  { code: 'NZ', name: 'New Zealand', capital: 'Wellington', continent: 'OC' }
]
const country = c => c && { ...c, continent: () => continent(continents.find(k => k.code === c.continent)) }
const continent = k => ({ ...k, countries: () => countries.filter(c => c.continent === k.code).map(country) })
const rootValue = {
  countries: () => countries.map(country),
  country: ({ code }) => country(countries.find(c => c.code === code)),
  continents: () => continents.map(continent),
  renameCountry: ({ code, name }) => country({ ...countries.find(c => c.code === code), name })
}

const api = http.createServer((req, res) => {
  let body = ''
  req.on('data', chunk => { body += chunk })
  req.on('end', async () => {
    let result
    try {
      const { query, variables, operationName } = JSON.parse(body)
      result = await graphql({ schema, source: query, rootValue, variableValues: variables, operationName })
    } catch (error) {
      result = { errors: [{ message: String(error.message) }] }
    }
    res.writeHead(200, { 'content-type': 'application/json' })
    res.end(JSON.stringify(result))
  })
})
api.unref()
api.listen(8821, '127.0.0.1', () => {
  process.argv.splice(1, 1)
  require(entry)
})
