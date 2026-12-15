using SampleApi.Features.Orders;

namespace SampleApi.Data;

public class AppDbContext
{
    public IOrderRepository Orders { get; }

    public AppDbContext(IOrderRepository orders)
    {
        Orders = orders;
    }

    public Task<int> SaveChangesAsync(CancellationToken ct = default)
    {
        return Task.FromResult(1);
    }
}

public interface IUnitOfWork
{
    IOrderRepository Orders { get; }
}

public interface IOrderRepository
{
    Task<OrderDto> FindByIdAsync(Guid id, CancellationToken ct = default);
    Task<OrderDto> AddAsync(string number, CancellationToken ct = default);
}

public class OrderRepository : IOrderRepository
{
    private readonly AppDbContext _db;

    public OrderRepository(AppDbContext db)
    {
        _db = db;
    }

    public Task<OrderDto> FindByIdAsync(Guid id, CancellationToken ct = default)
    {
        return _db.Orders.FirstOrDefaultAsync(id, ct);
    }

    public Task<OrderDto> AddAsync(string number, CancellationToken ct = default)
    {
        return Task.FromResult(new OrderDto(Guid.NewGuid(), number));
    }
}
