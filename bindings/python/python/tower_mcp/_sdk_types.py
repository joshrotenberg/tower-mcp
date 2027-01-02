"""Request and result models of `mcp.types` (mcp 2.x) that servers build or
read by attribute, as pydantic models with the SDK's field names (snake_case
in Python, camelCase on the wire). Loaded on demand by `tower_mcp.types`."""

import typing

import pydantic
from pydantic.alias_generators import to_camel


class MCPModel(pydantic.BaseModel):
    model_config = pydantic.ConfigDict(alias_generator=to_camel, populate_by_name=True)


class Annotations(MCPModel):
    audience: list[str] | None = None
    priority: typing.Annotated[float, pydantic.Field(ge=0.0, le=1.0)] | None = None
    last_modified: str | None = None


class RequestParams(MCPModel):
    meta: dict[str, typing.Any] | None = pydantic.Field(alias="_meta", default=None)


class Result(MCPModel):
    meta: dict[str, typing.Any] | None = pydantic.Field(alias="_meta", default=None)


class EmptyResult(Result):
    result_type: str | None = None


class PaginatedRequestParams(RequestParams):
    cursor: str | None = None


class PaginatedResult(Result):
    next_cursor: str | None = None


class SetLevelRequestParams(RequestParams):
    level: str


class SubscribeRequestParams(RequestParams):
    uri: str


class UnsubscribeRequestParams(RequestParams):
    uri: str


class Task(MCPModel):
    task_id: str
    status: str
    status_message: str | None = None
    created_at: str
    last_updated_at: str
    ttl: int | None
    poll_interval: int | None = None


class GetTaskRequestParams(RequestParams):
    task_id: str


class GetTaskPayloadRequestParams(RequestParams):
    task_id: str


class CancelTaskRequestParams(RequestParams):
    task_id: str


class GetTaskResult(Result, Task):
    pass


class CancelTaskResult(Result, Task):
    pass


class CreateTaskResult(Result):
    task: Task


class ListTasksResult(PaginatedResult):
    tasks: list[Task]


class TaskStatusNotificationParams(Task):
    meta: dict[str, typing.Any] | None = pydantic.Field(alias="_meta", default=None)


class TaskStatusNotification(MCPModel):
    method: typing.Literal["notifications/tasks/status"] = "notifications/tasks/status"
    params: TaskStatusNotificationParams


class ListResourcesResult(PaginatedResult):
    resources: list[typing.Any]


class ListResourceTemplatesResult(PaginatedResult):
    resource_templates: list[typing.Any]


class ListPromptsResult(PaginatedResult):
    prompts: list[typing.Any]


class ReadResourceResult(Result):
    contents: list[typing.Any]


NAMES = tuple(name for name, value in list(globals().items())
              if isinstance(value, type) and issubclass(value, MCPModel) and value is not MCPModel)
