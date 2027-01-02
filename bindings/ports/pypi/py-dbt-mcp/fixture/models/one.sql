select id, name from {{ ref('colors') }} where id <= 2
